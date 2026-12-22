//! Pricing rules and quotes. Prices are written as decimal strings (`"0.04 USD"`) and held as
//! exact micros, so a quote never rounds through floating point.
#[cfg(test)]
use nodecraft_types::ParamValues;
use nodecraft_types::{Currency, Error, ErrorKind, Money, Rounding, Value};
use serde::{Deserialize, Deserializer};
use std::collections::BTreeMap;

fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidInput, message)
}

/// A price parsed from `"<amount> <CUR>"`: up to six decimals, a three-letter currency.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Price(pub Money);

impl std::str::FromStr for Price {
    type Err = Error;
    fn from_str(text: &str) -> Result<Self, Error> {
        let bad = || invalid("a price is written as \"<amount> <currency>\", e.g. \"0.04 USD\"");
        let (amount, currency) = text.trim().split_once(' ').ok_or_else(bad)?;
        let currency = Currency::try_from(currency.trim().to_owned()).map_err(|_| bad())?;
        let (whole, fraction) = match amount.split_once('.') {
            Some((_, "")) => return Err(bad()),
            Some((whole, fraction)) => (whole, fraction),
            None => (amount, ""),
        };
        if whole.is_empty() || fraction.len() > 6 || !whole.bytes().chain(fraction.bytes()).all(|b| b.is_ascii_digit()) {
            return Err(bad());
        }
        let whole: u64 = whole.parse().map_err(|_| bad())?;
        // Pad the fraction to micros: "04" → 40000.
        let micros_fraction: u64 = format!("{fraction:0<6}").parse().map_err(|_| bad())?;
        let micros = whole.checked_mul(1_000_000).and_then(|w| w.checked_add(micros_fraction)).ok_or_else(|| invalid("price is too large"))?;
        Ok(Self(Money::new(currency, micros)))
    }
}

impl<'de> Deserialize<'de> for Price {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(|error: Error| serde::de::Error::custom(error.message))
    }
}

/// What a per-unit price counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    /// One provider job, including a mesh generation with a priced preset.
    Call,
    Image,
    Second,
    /// A second of video counted from its frames, 16 to a second, started seconds whole: fal
    /// bills Wan 2.2 by the second at that rate while the setting is a number of frames.
    #[serde(rename = "second_of_16_frames")]
    SecondOf16Frames,
    Megapixel,
    /// Priced per 1000; usage-based (LLM tokens), so without a `count` the quote waits for
    /// the run.
    ThousandTokens,
    ThousandCharacters,
    /// Priced per 1000 training steps (#167), counted from the trainer's steps setting; known
    /// before the run, so not usage-based.
    ThousandSteps,
}

impl Unit {
    /// How many counted units one priced unit covers.
    fn per(self) -> u64 {
        match self {
            Self::ThousandTokens | Self::ThousandCharacters | Self::ThousandSteps => 1000,
            Self::Call | Self::Image | Self::Second | Self::SecondOf16Frames | Self::Megapixel => 1,
        }
    }
    /// The priced count for a setting's whole number.
    fn counted(self, n: u64) -> u64 {
        if self == Self::SecondOf16Frames { n.div_ceil(16) } else { n }
    }
    pub fn usage_based(self) -> bool {
        matches!(self, Self::ThousandTokens | Self::ThousandCharacters)
    }
}

/// An additional charge per image supplied to a named input role (#31).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputFee {
    pub role: String,
    pub price: Price,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Pricing {
    /// Local or included models.
    Free,
    /// Composite measured usage with no reliable pre-submit amount. Never a zero/free quote.
    ByUsage { currency: Currency },
    /// One price per job.
    PerCall { price: Price },
    /// `price` per unit. The unit count is the value of parameter `count` (e.g. `num_images`,
    /// `duration`) after schema defaults, or `default_count` when the model has no such
    /// parameter value. `count` must be the only parameter that scales the cost.
    PerUnit {
        unit: Unit,
        price: Price,
        #[serde(default)]
        count: Option<String>,
        #[serde(default)]
        default_count: Option<u64>,
    },
    /// A price per started second of the source video a mode edits (#179), counted after the
    /// provider's cut (the mode's [`nodecraft_types::VideoEdit::uses_ms`]). The price is the one
    /// listed in `prices` for the value of the choice setting `param` (a resolution, say).
    PerSourceSecond { param: String, prices: BTreeMap<String, Price> },
    /// [`Self::PerUnit`] counted from parameter `count` (or `default_count`), at the price listed
    /// in `prices` for the value of the choice setting `param` (#742: a second of video, priced by
    /// its resolution; #47: one image, priced by its size).
    PerUnitByChoice {
        unit: Unit,
        #[serde(default)]
        count: Option<String>,
        #[serde(default)]
        default_count: Option<u64>,
        param: String,
        prices: BTreeMap<String, Price>,
        /// Paid reference images are counted from the planned inputs, never a user setting.
        #[serde(default)]
        input_fee: Option<InputFee>,
    },
    /// By the output's area (#1062, Black Forest Labs' FLUX.2): `first` for the first megapixel
    /// and `additional` for each further one, the area (`width` × `height` settings) rounded up
    /// to whole megapixels of 1024 × 1024 pixels, never less than one.
    PerOutputMegapixel {
        width: String,
        height: String,
        first: Price,
        additional: Price,
        /// The setting that says how many images of that size one job makes; one without it.
        #[serde(default)]
        images: Option<String>,
        /// Count megapixels of 1,000,000 pixels, for a provider that doesn't say which it means:
        /// never fewer than the binary ones.
        #[serde(default)]
        decimal: bool,
    },
    /// The most a model billed by measured usage can cost for the text it is sent: `short` for a
    /// text of at most `short_bytes` UTF-8 bytes, `long` for a longer one or one not known yet.
    ByTextLength { short_bytes: u64, short: Price, long: Price },
}

/// Pixels in one priced megapixel (1024 × 1024).
pub const MEGAPIXEL: u64 = 1024 * 1024;

impl Pricing {
    pub fn currency(&self) -> Option<Currency> {
        match self {
            Self::Free => None,
            Self::ByUsage { currency } => Some(*currency),
            Self::PerCall { price }
            | Self::PerUnit { price, .. }
            | Self::PerOutputMegapixel { first: price, .. }
            | Self::ByTextLength { long: price, .. } => Some(price.0.currency),
            Self::PerSourceSecond { prices, .. } | Self::PerUnitByChoice { prices, .. } => prices.values().next().map(|price| price.0.currency),
        }
    }

    /// The price of one job given its **resolved** parameters (schema defaults applied; use
    /// [`crate::ModelDescriptor::quote`]), rounded up, or `None` when it depends on usage the
    /// run hasn't measured yet. Free models quote zero in `fallback`.
    #[cfg(test)]
    pub(crate) fn quote(&self, params: &ParamValues, fallback: Currency) -> Result<Option<Money>, Error> {
        self.quote_lookup(|name| params.get(name), fallback)
    }

    /// Price already validated, effective visible values without owning a parameter map.
    /// The caller must apply schema defaults/visibility and descriptor validation first.
    pub fn quote_lookup<'a>(&self, get: impl Fn(&str) -> Option<&'a Value>, fallback: Currency) -> Result<Option<Money>, Error> {
        self.quote_source(get, None, fallback)
    }

    /// [`Self::quote_lookup`] for a job whose source video is `source_ms` long once the provider
    /// has cut it (#179). A price per source second without that length is `None`: it isn't
    /// known until the source is.
    pub fn quote_source<'a>(&self, get: impl Fn(&str) -> Option<&'a Value>, source_ms: Option<u64>, fallback: Currency) -> Result<Option<Money>, Error> {
        self.quote_source_inputs(get, source_ms, None, fallback)
    }

    /// As [`Self::quote_source`], including the number of images supplied to `input_fee.role`.
    /// Unknown reference counts leave the whole quote unknown, rather than omit a paid input.
    pub fn quote_source_inputs<'a>(
        &self,
        get: impl Fn(&str) -> Option<&'a Value>,
        source_ms: Option<u64>,
        input_count: Option<u64>,
        fallback: Currency,
    ) -> Result<Option<Money>, Error> {
        match self {
            Self::PerSourceSecond { param, prices } => {
                let Some(ms) = source_ms else { return Ok(None) };
                let price = chosen(&get, param, prices)?;
                // Started seconds, and never less than one.
                price.0.checked_mul_ratio(ms.div_ceil(1000).max(1), 1, Rounding::Up).map(Some)
            }
            Self::PerUnitByChoice { unit, count, default_count, param, prices, input_fee } => {
                let price = *chosen(&get, param, prices)?;
                let base = Self::PerUnit { unit: *unit, price, count: count.clone(), default_count: *default_count }.quote_source(get, None, fallback)?;
                match (base, input_fee, input_count) {
                    (Some(base), Some(fee), Some(count)) => base.checked_add(fee.price.0.checked_mul_ratio(count, 1, Rounding::Up)?).map(Some),
                    (_, Some(_), None) => Ok(None),
                    _ => Ok(base),
                }
            }
            Self::PerOutputMegapixel { width, height, first, additional, images, decimal } => {
                let side = |name: &str| match get(name) {
                    Some(Value::Unsigned(n)) => Ok(n.0),
                    Some(Value::Integer(n)) => u64::try_from(n.0).map_err(|_| invalid("an image side can't be negative")),
                    _ => Err(invalid("the price depends on the image's width and height")),
                };
                let images = match images {
                    None => 1,
                    Some(name) => match get(name) {
                        Some(Value::Unsigned(n)) => n.0.max(1),
                        _ => return Err(invalid("the price depends on how many images are made")),
                    },
                };
                let area = side(width)?.checked_mul(side(height)?).ok_or_else(|| invalid("the image's area is out of range"))?;
                let megapixels = area.div_ceil(if *decimal { 1_000_000 } else { MEGAPIXEL }).max(1);
                let one = first.0.checked_add(additional.0.checked_mul_ratio(megapixels - 1, 1, Rounding::Up)?)?;
                one.checked_mul_ratio(images, 1, Rounding::Up).map(Some)
            }
            Self::ByTextLength { long, .. } => Ok(Some(long.0)),
            Self::Free => Ok(Some(Money::zero(fallback))),
            Self::ByUsage { .. } => Ok(None),
            Self::PerCall { price } => Ok(Some(price.0)),
            Self::PerUnit { unit, price, count, default_count } => {
                let value = count.as_ref().and_then(|name| get(name));
                let per = unit.per();
                match (value, default_count) {
                    (None, Some(n)) => price.0.checked_mul_ratio(*n, per, Rounding::Up).map(Some),
                    (None, None) if unit.usage_based() => Ok(None),
                    (None, None) => Err(invalid("this model's price needs a count")),
                    (Some(Value::Unsigned(n)), _) => price.0.checked_mul_ratio(unit.counted(n.0), per, Rounding::Up).map(Some),
                    (Some(Value::Integer(n)), _) => {
                        let n = u64::try_from(n.0).map_err(|_| invalid("a price count can't be negative"))?;
                        price.0.checked_mul_ratio(unit.counted(n), per, Rounding::Up).map(Some)
                    }
                    // A choice of whole numbers, such as a clip's "5" or "10" seconds.
                    (Some(Value::Text(choice)), _) => {
                        let n = choice_count(choice).ok_or_else(|| invalid("a price count parameter must be a number"))?;
                        price.0.checked_mul_ratio(unit.counted(n), per, Rounding::Up).map(Some)
                    }
                    (Some(Value::Number(_)), _) if *unit == Unit::SecondOf16Frames => Err(invalid("a number of frames is a whole number")),
                    (Some(Value::Number(n)), _) => {
                        let micros = ceil_micros(n.get()).ok_or_else(|| invalid("a price count is out of range"))?;
                        let denominator = per.checked_mul(1_000_000).ok_or_else(|| invalid("a price count is out of range"))?;
                        price.0.checked_mul_ratio(micros, denominator, Rounding::Up).map(Some)
                    }
                    (Some(_), _) => Err(invalid("a price count parameter must be a number")),
                }
            }
        }
    }
}

/// The whole number a choice's value stands for, when it is one of at least 1.
pub(crate) fn choice_count(value: &str) -> Option<u64> {
    (value.len() <= 9 && value.bytes().all(|b| b.is_ascii_digit())).then(|| value.parse().ok()).flatten().filter(|n| *n >= 1)
}

/// The price listed for the value of choice setting `param`.
fn chosen<'p, 'a>(get: &impl Fn(&str) -> Option<&'a Value>, param: &str, prices: &'p BTreeMap<String, Price>) -> Result<&'p Price, Error> {
    match get(param) {
        Some(Value::Text(choice)) => prices.get(choice.as_str()).ok_or_else(|| invalid("this setting has no listed price")),
        _ => Err(invalid("the price depends on a setting that has no value")),
    }
}

/// What a chat model bills for the tokens a run reports using (#595), per 1000 tokens. A run is
/// quoted by [`Pricing`] before it is sent (an upper bound on the reply) and charged at these
/// rates once the reply says how many tokens it used.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenRates {
    /// Per 1000 prompt tokens.
    pub input: Price,
    /// Per 1000 reply tokens, thinking included.
    pub output: Price,
    /// The rates for a long prompt, if the model has them.
    #[serde(default)]
    pub long: Option<LongPrompt>,
}

/// Rates that apply to the whole request once its prompt has more than `above` tokens.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LongPrompt {
    pub above: u64,
    pub input: Price,
    pub output: Price,
}

impl TokenRates {
    /// Every price these rates hold.
    pub(crate) fn prices(&self) -> impl Iterator<Item = Price> + '_ {
        [self.input, self.output].into_iter().chain(self.long.iter().flat_map(|long| [long.input, long.output]))
    }

    /// What `input` prompt tokens and `output` reply tokens cost, each part rounded up to the micro.
    pub fn cost(&self, input: u64, output: u64) -> Result<Money, Error> {
        let (input_price, output_price) = match &self.long {
            Some(long) if input > long.above => (long.input, long.output),
            _ => (self.input, self.output),
        };
        let input = input_price.0.checked_mul_ratio(input, 1000, Rounding::Up)?;
        input.checked_add(output_price.0.checked_mul_ratio(output, 1000, Rounding::Up)?)
    }
}

/// `⌈x × 10⁶⌉`, never below either reading of the count: the float's exact binary value, or the
/// shortest decimal that is written into the provider request (which can be slightly larger).
/// `None` for negative, non-finite or too-large values.
fn ceil_micros(x: f64) -> Option<u64> {
    // `-0.0` is zero (it would print as "-0").
    let x = if x == 0.0 { 0.0 } else { x };
    Some(binary_ceil_micros(x)?.max(decimal_ceil_micros(x)?))
}

/// `⌈d × 10⁶⌉` for `d`, the shortest decimal that reads back as `x` (Rust's `Display`, which never
/// uses an exponent). That is the value serde writes, or the next-larger shortest decimal on exact
/// ties, so never below it.
fn decimal_ceil_micros(x: f64) -> Option<u64> {
    let text = format!("{x}");
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    let whole: u64 = whole.parse().ok()?;
    let (kept, rest) = fraction.split_at(fraction.len().min(6));
    let kept: u64 = format!("{kept:0<6}").parse().ok()?;
    let round_up = u64::from(rest.bytes().any(|b| b != b'0'));
    whole.checked_mul(1_000_000)?.checked_add(kept)?.checked_add(round_up)
}

/// `⌈x × 10⁶⌉` computed exactly from the float's binary value.
fn binary_ceil_micros(x: f64) -> Option<u64> {
    if !x.is_finite() || x < 0.0 {
        return None;
    }
    let bits = x.to_bits();
    let exponent = i32::try_from((bits >> 52) & 0x7ff).ok()?;
    let fraction = bits & ((1u64 << 52) - 1);
    // x = mantissa × 2^power, exactly.
    let (mantissa, power) = if exponent == 0 { (fraction, -1074) } else { (fraction | (1u64 << 52), exponent - 1075) };
    let scaled = u128::from(mantissa).checked_mul(1_000_000)?;
    let micros = if power >= 0 {
        scaled.checked_mul(1u128.checked_shl(u32::try_from(power).ok()?)?)?
    } else {
        let shift = u32::try_from(-power).ok()?;
        if shift >= 128 {
            u128::from(scaled > 0)
        } else {
            let denominator = 1u128 << shift;
            scaled / denominator + u128::from(scaled % denominator != 0)
        }
    };
    u64::try_from(micros).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use nodecraft_types::{Integer, Number, Unsigned};

    fn usd(micros: u64) -> Money {
        Money::new(Currency::USD, micros)
    }

    #[test]
    fn prices_parse_exactly_and_reject_junk() {
        assert_eq!("0.04 USD".parse::<Price>().unwrap().0, usd(40_000));
        assert_eq!("12 EUR".parse::<Price>().unwrap().0, Money::new(Currency::EUR, 12_000_000));
        assert_eq!("0.000001 USD".parse::<Price>().unwrap().0, usd(1));
        for bad in
            ["", "0.04", "USD 0.04", ".5 USD", "1. USD", "1.0000001 USD", "-1 USD", "1e3 USD", "1,5 USD", "0.04 usd", "99999999999999999999 USD", "٣ USD"]
        {
            assert!(bad.parse::<Price>().is_err(), "{bad}");
        }
    }

    #[test]
    fn quotes_count_units_and_round_up() {
        let price = "0.05 USD".parse::<Price>().unwrap();
        let per_second = Pricing::PerUnit { unit: Unit::Second, price, count: Some("duration".into()), default_count: Some(5) };
        let mut params = ParamValues::new();
        assert_eq!(per_second.quote(&params, Currency::USD).unwrap(), Some(usd(250_000)));
        params.insert("duration".into(), Value::Number(Number::new(2.5).unwrap()));
        assert_eq!(per_second.quote(&params, Currency::USD).unwrap(), Some(usd(125_000)));
        params.insert("duration".into(), Value::Number(Number::new(0.0000001).unwrap()));
        // A sliver of a unit still costs at least one micro.
        assert_eq!(per_second.quote(&params, Currency::USD).unwrap(), Some(usd(1)));
        params.insert("duration".into(), Value::Unsigned(Unsigned(3)));
        assert_eq!(per_second.quote(&params, Currency::USD).unwrap(), Some(usd(150_000)));
        params.insert("duration".into(), Value::Integer(Integer(-1)));
        assert!(per_second.quote(&params, Currency::USD).is_err());
        params.insert("duration".into(), Value::Unsigned(Unsigned(u64::MAX)));
        assert_eq!(per_second.quote(&params, Currency::USD).unwrap_err().kind, ErrorKind::Overflow);
        params.insert("duration".into(), Value::Number(Number::new(2e13).unwrap()));
        assert!(per_second.quote(&params, Currency::USD).is_err());
        params.insert("duration".into(), Value::Text("long".into()));
        assert!(per_second.quote(&params, Currency::USD).is_err());
    }

    #[test]
    fn a_count_is_priced_by_the_chosen_setting() {
        let prices = [("720p", "0.10 USD"), ("1080p", "0.12 USD")].map(|(k, v)| (k.to_owned(), v.parse::<Price>().unwrap())).into();
        let pricing = Pricing::PerUnitByChoice {
            unit: Unit::Second,
            count: Some("duration".into()),
            default_count: None,
            param: "resolution".into(),
            prices,
            input_fee: None,
        };
        let mut params = ParamValues::new();
        params.insert("duration".into(), Value::Unsigned(Unsigned(8)));
        assert!(pricing.quote(&params, Currency::USD).is_err(), "no resolution chosen");
        params.insert("resolution".into(), Value::Text("1080p".into()));
        assert_eq!(pricing.quote(&params, Currency::USD).unwrap(), Some(usd(960_000)));
        params.insert("resolution".into(), Value::Text("720p".into()));
        assert_eq!(pricing.quote(&params, Currency::USD).unwrap(), Some(usd(800_000)));
        params.insert("resolution".into(), Value::Text("4k".into()));
        assert!(pricing.quote(&params, Currency::USD).is_err(), "an unlisted choice");
        params.insert("resolution".into(), Value::Text("720p".into()));
        params.remove("duration");
        assert!(pricing.quote(&params, Currency::USD).is_err(), "no count");
        assert_eq!(pricing.currency(), Some(Currency::USD));
    }

    #[test]
    fn a_fixed_count_is_priced_by_the_chosen_setting() {
        // #47: one image a request, priced by its size.
        let prices = [("1K", "0.0672 USD"), ("4K", "0.1512 USD")].map(|(k, v)| (k.to_owned(), v.parse::<Price>().unwrap())).into();
        let pricing = Pricing::PerUnitByChoice { unit: Unit::Image, count: None, default_count: Some(1), param: "image_size".into(), prices, input_fee: None };
        let mut params = ParamValues::new();
        assert!(pricing.quote(&params, Currency::USD).is_err(), "no size chosen");
        params.insert("image_size".into(), Value::Text("4K".into()));
        assert_eq!(pricing.quote(&params, Currency::USD).unwrap(), Some(usd(151_200)));
        params.insert("image_size".into(), Value::Text("1K".into()));
        assert_eq!(pricing.quote(&params, Currency::USD).unwrap(), Some(usd(67_200)));
    }

    #[test]
    fn fractional_counts_convert_exactly_and_round_up() {
        assert_eq!(ceil_micros(2.5), Some(2_500_000));
        assert_eq!(ceil_micros(0.0), Some(0));
        assert_eq!(ceil_micros(0.0000001), Some(1));
        assert_eq!(ceil_micros(f64::MIN_POSITIVE / 4.0), Some(1));
        // 0.1 is slightly above one tenth in binary, so it costs one micro more, never less.
        assert_eq!(ceil_micros(0.1), Some(100_001));
        // The review's case: plain f64 multiplication would round this down to …020.
        assert_eq!(ceil_micros(10000000000.000021), Some(10_000_000_000_000_021));
        // The binary value of this count is …0.001953125, but the request says …0.002: quote that.
        assert_eq!(ceil_micros(10000000000000.002), Some(10_000_000_000_000_002_000));
        assert_eq!(decimal_ceil_micros(1.0000004), Some(1_000_001));
        assert_eq!(decimal_ceil_micros(3.0), Some(3_000_000));
        assert_eq!(ceil_micros(-0.0), Some(0));
        for bad in [-1.0, f64::NAN, f64::INFINITY, 1e300, 1.9e13] {
            assert_eq!(ceil_micros(bad), None, "{bad}");
        }
    }

    #[test]
    fn thousand_units_divide_their_count() {
        let price = "0.002 USD".parse::<Price>().unwrap();
        let tokens = Pricing::PerUnit { unit: Unit::ThousandTokens, price, count: Some("max_tokens".into()), default_count: None };
        let mut params = ParamValues::new();
        // Usage-based without a count: quoted at run time.
        assert_eq!(tokens.quote(&params, Currency::USD).unwrap(), None);
        params.insert("max_tokens".into(), Value::Unsigned(Unsigned(4096)));
        // 4.096 thousand × 0.002 = 0.008192, rounded up to the micro.
        assert_eq!(tokens.quote(&params, Currency::USD).unwrap(), Some(usd(8_192)));
        params.insert("max_tokens".into(), Value::Unsigned(Unsigned(1)));
        assert_eq!(tokens.quote(&params, Currency::USD).unwrap(), Some(usd(2)));
        assert_eq!(Pricing::Free.quote(&ParamValues::new(), Currency::EUR).unwrap(), Some(Money::zero(Currency::EUR)));
    }

    #[test]
    fn frames_count_as_started_seconds_and_a_choice_of_seconds_as_its_number() {
        let price = "0.04 USD".parse::<Price>().unwrap();
        let per = |unit| Pricing::PerUnit { unit, price, count: Some("n".into()), default_count: None };
        let quote = |unit, value| per(unit).quote(&[("n".to_owned(), value)].into(), Currency::USD);
        for (frames, micros) in [(1, 40_000), (16, 40_000), (17, 80_000), (80, 200_000), (81, 240_000), (161, 440_000)] {
            assert_eq!(quote(Unit::SecondOf16Frames, Value::Unsigned(Unsigned(frames))).unwrap(), Some(usd(micros)), "{frames}");
        }
        assert!(quote(Unit::SecondOf16Frames, Value::Number(Number::new(80.5).unwrap())).is_err());
        assert_eq!(quote(Unit::Second, Value::Text("10".into())).unwrap(), Some(usd(400_000)));
        for junk in ["", "0", "-5", "5 s", "+5", "1e3", "٣", "99999999999999999999"] {
            assert!(quote(Unit::Second, Value::Text(junk.into())).is_err(), "{junk}");
        }
    }

    #[test]
    fn an_area_price_counts_images_and_can_count_decimal_megapixels() {
        let price = "0.003 USD".parse::<Price>().unwrap();
        let area = |decimal, images: Option<&str>| Pricing::PerOutputMegapixel {
            width: "w".into(),
            height: "h".into(),
            first: price,
            additional: price,
            images: images.map(str::to_owned),
            decimal,
        };
        let params = |side: u64, n: u64| -> ParamValues {
            [("w", side), ("h", side), ("n", n)].map(|(name, v)| (name.to_owned(), Value::Unsigned(Unsigned(v)))).into()
        };
        assert_eq!(area(false, None).quote(&params(1024, 4), Currency::USD).unwrap(), Some(usd(3_000)));
        assert_eq!(area(true, None).quote(&params(1024, 4), Currency::USD).unwrap(), Some(usd(6_000)), "1,048,576 pixels is over a million");
        assert_eq!(area(true, Some("n")).quote(&params(1000, 4), Currency::USD).unwrap(), Some(usd(12_000)));
        assert_eq!(area(true, Some("n")).quote(&params(1024, 3), Currency::USD).unwrap(), Some(usd(18_000)));
        assert!(area(true, Some("missing")).quote(&params(1024, 1), Currency::USD).is_err());
        assert!(area(true, Some("n")).quote(&params(1024, u64::MAX), Currency::USD).is_err());
    }

    #[test]
    fn token_rates_charge_measured_usage_and_switch_for_a_long_prompt() {
        let rates: TokenRates =
            toml::from_str("input = \"0.0001 USD\"\noutput = \"0.0005 USD\"\nlong = { above = 100000, input = \"0.0005 USD\", output = \"0.0025 USD\" }")
                .unwrap();
        // 1,000 × 0.0001 + 2,000 × 0.0005.
        assert_eq!(rates.cost(1_000, 2_000).unwrap(), usd(1_100));
        assert_eq!(rates.cost(100_000, 0).unwrap(), usd(10_000), "at the threshold: the short rate");
        assert_eq!(rates.cost(100_001, 1_000).unwrap(), usd(50_001 + 2_500), "over it: the long rate for the whole request");
        assert_eq!(rates.cost(1, 1).unwrap(), usd(2), "each part rounds up");
        assert_eq!(rates.cost(0, 0).unwrap(), usd(0));
        assert!(rates.cost(u64::MAX, u64::MAX).is_err());
        assert!(toml::from_str::<TokenRates>("input = \"1 USD\"\noutput = \"1 USD\"\nper = 5").is_err(), "unknown fields");
    }
}

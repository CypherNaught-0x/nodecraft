use super::*;
use nodecraft_catalog::Catalog;
use nodecraft_nodes::{GenerateInput, ModeId};
use nodecraft_types::{Currency, NodeId};

fn model(provider: &str) -> ModelDescriptor {
    Catalog::from_toml(&format!(
        r#"[[model]]
id = "fixture.speech"
provider = "{provider}"
provider_model = "speech"
label = "Speech"
description = "Deterministic character pricing fixture"
latency_s = 0
quality = 1
pricing = {{ type = "per_unit", unit = "thousand_characters", price = "0.08 USD" }}
[[model.modes]]
id = "text-to-speech"
output = "audio"
inputs = [{{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }}]
"#
    ))
    .unwrap()
    .get("fixture.speech")
    .unwrap()
    .clone()
}

fn step(provider: &str, values: &[Value]) -> Step {
    let node = NodeId::from_bytes([67; 16]);
    Step {
        node,
        kind: "fixture.speech".into(),
        mode: ModeId::new("text-to-speech").unwrap(),
        after: vec![],
        inputs: vec![],
        jobs: Some(
            values
                .iter()
                .map(|value| JobSpec::Generate {
                    instance: None,
                    node,
                    provider: provider.into(),
                    model: "speech".into(),
                    params: Default::default(),
                    inputs: vec![GenerateInput { role: "prompt".into(), value: value.clone() }],
                    outputs: vec![],
                })
                .collect(),
        ),
        fanout: None,
        variations: 1,
        asked: 1,
        jobs_each: None,
    }
}

fn price(model: &ModelDescriptor, step: &Step) -> Result<Option<Money>, Error> {
    let mut bytes = crate::planner::MAX_PLAN_INPUT_BYTES;
    quote(model, step, &mut bytes)
}

#[test]
fn speech_counts_the_trimmed_unicode_text_the_adapter_sends() {
    let step = step("elevenlabs", &[Value::Text("\n雪é🙂\t".into())]);
    assert_eq!(price(&model("elevenlabs"), &step).unwrap(), Some(Money::new(Currency::USD, 240)));
    let mut low_rate = model("elevenlabs");
    if let Pricing::PerUnit { price, .. } = &mut low_rate.pricing {
        price.0.micros = 1;
    }
    assert_eq!(price(&low_rate, &step).unwrap().unwrap().micros, 1, "fractional micros round upward");
}

#[test]
fn unmodelled_adapters_stay_unknown_and_speech_refuses_multiple_prompts() {
    let values = [Value::List(vec![Value::Text(" 雪 ".into()), Value::List(vec![Value::Text("é🙂".into())])])];
    let mut unmodelled = step("mock", &values);
    if let Some(JobSpec::Generate { params, .. }) = unmodelled.jobs.as_mut().and_then(|jobs| jobs.first_mut()) {
        params.insert("instructions".into(), Value::Text("Additional billed instructions".into()));
    }
    assert!(price(&model("mock"), &unmodelled).unwrap().is_none());
    assert!(price(&model("elevenlabs"), &step("elevenlabs", &values)).unwrap().is_none(), "speech refuses multiple prompt values");
}

#[test]
fn a_fanned_step_uses_the_dearest_known_job() {
    let step = step("elevenlabs", &[Value::Text("a".into()), Value::Text("雪é🙂".into())]);
    assert_eq!(price(&model("elevenlabs"), &step).unwrap().unwrap().micros, 240);
}

#[test]
fn deferred_unmatched_and_nontext_work_stays_unknown() {
    let model = model("elevenlabs");
    let mut deferred = step("elevenlabs", &[Value::Text("known only later".into())]);
    deferred.jobs = None;
    assert!(price(&model, &deferred).unwrap().is_none());
    assert!(price(&model, &step("other", &[Value::Text("x".into())])).unwrap().is_none());
    assert!(price(&model, &step("elevenlabs", &[Value::Bool(true)])).unwrap().is_none());
    assert!(price(&model, &step("elevenlabs", &[])).unwrap().is_none());
}

#[test]
fn other_pricing_rules_and_explicit_counts_are_not_reinterpreted() {
    let mut model = model("elevenlabs");
    let step = step("elevenlabs", &[Value::Text("hello".into())]);
    for pricing in [
        Pricing::Free,
        Pricing::ByUsage { currency: Currency::USD },
        Pricing::PerUnit { unit: Unit::ThousandTokens, price: "0.08 USD".parse().unwrap(), count: None, default_count: None },
        Pricing::PerUnit { unit: Unit::ThousandCharacters, price: "0.08 USD".parse().unwrap(), count: Some("count".into()), default_count: None },
        Pricing::PerUnit { unit: Unit::ThousandCharacters, price: "0.08 USD".parse().unwrap(), count: None, default_count: Some(1000) },
    ] {
        model.pricing = pricing;
        assert!(price(&model, &step).unwrap().is_none());
    }
}

#[test]
fn quote_work_and_nested_input_depth_are_bounded() {
    let model = model("elevenlabs");
    let work = step("elevenlabs", &[Value::Text("hello".into())]);
    assert!(quote(&model, &work, &mut 0).is_err());
    let mut nested = Value::Text("x".into());
    for _ in 0..=nodecraft_graph::MAX_VALUE_DEPTH {
        nested = Value::List(vec![nested]);
    }
    assert!(price(&model, &step("elevenlabs", &[nested])).is_err());
}

#[test]
fn a_price_by_text_length_takes_the_short_one_only_for_texts_known_to_be_short() {
    let catalog = Catalog::builtin().unwrap();
    let model = catalog.get("openai-audio.realtime-mini").unwrap();
    let work = |texts: &[&str]| {
        let mut step = step("openai-audio", &texts.iter().map(|text| Value::Text((*text).into())).collect::<Vec<_>>());
        for job in step.jobs.as_mut().unwrap() {
            if let JobSpec::Generate { model: remote, .. } = job {
                *remote = model.provider_model.clone();
            }
        }
        step
    };
    let micros = |step: &Step| price(model, step).unwrap().map(|money| money.micros);
    assert_eq!(micros(&work(&["A paper boat."])), Some(94_000));
    assert_eq!(micros(&work(&["a".repeat(1000).as_str()])), Some(94_000));
    assert_eq!(micros(&work(&["a".repeat(1001).as_str()])), Some(670_000));
    // Bytes, not characters: 500 of these are 1,500 bytes.
    assert_eq!(micros(&work(&["雪".repeat(500).as_str()])), Some(670_000));
    assert_eq!(micros(&work(&["short", "a".repeat(2000).as_str()])), Some(670_000), "the dearest job of a batch");
    let mut deferred = work(&["short"]);
    deferred.jobs = None;
    assert_eq!(micros(&deferred), None, "admission keeps the long price until the text is known");
}

#[test]
fn kokoro_counts_bytes_as_the_most_characters_fal_can_count() {
    let model = Catalog::builtin().unwrap().get("fal.kokoro").unwrap().clone();
    let mut work = step("fal", &[Value::Text("雪é🙂 a".into())]);
    for job in work.jobs.as_mut().unwrap() {
        if let JobSpec::Generate { model: remote, .. } = job {
            *remote = model.provider_model.clone();
        }
    }
    assert_eq!(price(&model, &work).unwrap().unwrap().micros, 220);
}

#[test]
fn minimax27_utf8_quote_never_counts_fewer_units_than_unicode_or_utf16_and_respects_identity() {
    let model = Catalog::builtin().unwrap().get("fal.minimax-speech28-hd").unwrap().clone();
    let text = " 雪é🙂 ";
    let mut work = step("fal", &[Value::Text(text.into())]);
    for job in work.jobs.as_mut().unwrap() {
        if let JobSpec::Generate { model: remote, .. } = job {
            *remote = model.provider_model.clone();
        }
    }
    let count = text.len() as u64;
    assert!(count >= text.chars().count() as u64 && count >= text.encode_utf16().count() as u64);
    assert_eq!(price(&model, &work).unwrap().unwrap().micros, count * 100);
    work.jobs = None;
    assert!(price(&model, &work).unwrap().is_none());
    let mut other = model.clone();
    other.provider_model = "fal-ai/kokoro/american-english".into();
    assert!(price(&other, &step("fal", &[Value::Text("hello".into())])).unwrap().is_none());
}

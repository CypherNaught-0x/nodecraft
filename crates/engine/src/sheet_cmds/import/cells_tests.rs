use super::*;
use nodecraft_types::{Choice, Modality};

fn spec(control: ParamControl) -> ParamSpec {
    ParamSpec { name: "it".into(), label: "It".into(), description: None, control, required: false, default: None, visible_if: None }
}
fn is(control: ParamControl, cell: &str) -> Result<Value, String> {
    setting(&spec(control), cell)
}
fn slider(cell: &str) -> Result<Value, String> {
    let at = |n| Some(Number::new(n).unwrap());
    is(ParamControl::Slider { min: at(0.0), max: at(2000.0), step: Number::new(0.5).unwrap() }, cell)
}
fn steps(cell: &str) -> Result<Value, String> {
    is(ParamControl::Unsigned { min: Some(Unsigned(8)), max: Some(Unsigned(2048)), step: Unsigned(8) }, cell)
}
fn number(value: f64) -> Result<Value, String> {
    Ok(Value::Number(Number::new(value).unwrap()))
}

#[test]
fn numbers_are_read_as_spreadsheets_write_them() {
    for (cell, value) in [
        ("7.5", 7.5),
        ("7,5", 7.5),
        (" 7 ", 7.0),
        ("+7", 7.0),
        ("0,125", 0.125),
        ("1.125", 1.125),
        (",5", 0.5),
        ("5.", 5.0),
        ("1E+03", 1000.0),
        ("\u{a0}12", 12.0),
    ] {
        assert_eq!(slider(cell), number(value), "{cell}");
    }
    for (cell, value) in [("16", 16), ("16.0", 16), ("16,00", 16), ("+16", 16)] {
        assert_eq!(steps(cell), Ok(Value::Unsigned(Unsigned(value))), "{cell}");
    }
    let whole = |cell| is(ParamControl::Integer { min: None, max: None, step: Unsigned(1) }, cell);
    assert_eq!(whole("−3"), Ok(Value::Integer(Integer(-3))));
    assert_eq!(whole("-9223372036854775808"), Ok(Value::Integer(Integer(i64::MIN))));
    assert_eq!(is(ParamControl::Seed { max: None }, "18446744073709551615"), Ok(Value::Unsigned(Unsigned(u64::MAX))), "to the last digit");
}

#[test]
fn a_number_that_could_be_another_is_refused_and_none_is_changed() {
    for cell in ["1,500", "1,234.5", "1.234,5", "1 500", "1'500", "1.2.3"] {
        assert!(slider(cell).unwrap_err().contains("thousands"), "{cell}");
    }
    assert!(steps("1.024").unwrap_err().contains("thousands"), "1024, or 1.024?");
    assert!(steps("1.02E+03").unwrap_err().contains("shortened"));
    for cell in ["abc", "50%", "12:30", "NaN", "inf", "1e", "e5", ".", "-", "--1", "0x10", "=1+1", "1e99999", "𝟙"] {
        assert_eq!(slider(cell).unwrap_err(), "It is a number from 0 to 2000", "{cell}");
    }
    for cell in ["20", "0", "4096", "-8", "7.5", "16.5", "99999999999999999999999999999999999999999999"] {
        assert_eq!(steps(cell).unwrap_err(), "It is a whole number from 8 to 2048, in steps of 8", "{cell}");
    }
    assert_eq!(slider("2000.5").unwrap_err(), "It is a number from 0 to 2000");
    assert_eq!(slider("1e999").unwrap_err(), "It is a number from 0 to 2000", "too large for a number at all");
    assert_eq!(is(ParamControl::Seed { max: Some(Unsigned(9)) }, "10").unwrap_err(), "It is a whole number from 0 to 9");
}

#[test]
fn choices_go_by_their_value_or_label() {
    let choice = |value: &str, label: &str| Choice { value: value.into(), label: label.into() };
    let control =
        ParamControl::Choice { options: vec![choice("16:9", "Wide"), choice("1:1", "Square"), choice("A", "One"), choice("a", "Two"), choice("Two", "x")] };
    for (cell, value) in [("16:9", "16:9"), ("wide", "16:9"), (" Square ", "1:1"), ("a", "a"), ("A", "A"), ("one", "A"), ("Two", "Two")] {
        assert_eq!(is(control.clone(), cell), Ok(Value::Text(value.into())), "{cell}");
    }
    // Excel makes a time of 16:9; and `TWO` is one choice's value and another's label.
    assert_eq!(is(control.clone(), "16:09:00").unwrap_err(), "It is one of 16:9 (Wide), 1:1 (Square), A (One), a (Two), Two (x)");
    assert!(is(control, "TWO").is_err());
    let many = ParamControl::Choice { options: (0..20).map(|n| choice(&n.to_string(), &n.to_string())).collect() };
    assert!(is(many, "x").unwrap_err().ends_with("6, 7 and 12 more"));
}

#[test]
fn the_other_settings_take_what_they_are_and_nothing_else() {
    for (cell, on) in [("TRUE", true), ("wahr", true), ("Ja", true), ("1", true), ("FALSCH", false), ("no", false), ("0", false), ("off", false)] {
        assert_eq!(is(ParamControl::Toggle, cell), Ok(Value::Bool(on)));
    }
    assert!(is(ParamControl::Toggle, "maybe").unwrap_err().contains("true or false"));
    let text = |max_bytes| ParamControl::Text { multiline: false, max_bytes };
    assert_eq!(is(text(20), " =SUM(A1) "), Ok(Value::Text(" =SUM(A1) ".into())), "text to the letter");
    assert_eq!(is(text(3), "four").unwrap_err(), "It is at most 3 bytes long");
    assert_eq!(is(ParamControl::Color, " #3366FF "), Ok(Value::Text("#3366FF".into())));
    assert!(is(ParamControl::Color, "blue").unwrap_err().contains("#3366ff"));
    assert!(is(ParamControl::Asset { modality: Modality::Image }, "C:\\fox.png").unwrap_err().contains("brings no files"));
    assert!(is(ParamControl::Model, "x").is_err());
}

proptest::proptest! {
    #[test]
    fn no_cell_panics(cell in "[-+0-9.,'eE% \u{a0}:=a-c−]{0,40}") {
        let _ = (slider(&cell), steps(&cell), is(ParamControl::Seed { max: None }, &cell), is(ParamControl::Toggle, &cell), is(ParamControl::Color, &cell));
    }
}

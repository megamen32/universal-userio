use super::*;
use serde_json::Value;

#[test]
fn exact_ordinary_python_iso_timestamp_reference() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../tests/fixtures/telegram_event_date.json")).unwrap();
    for case in cases {
        let result = timestamp(case["raw"].as_str().unwrap());
        if let Some(expected) = case["timestamp"].as_f64() {
            assert_eq!(result, Ok(expected), "{case}");
        } else {
            let expected = match case["error"].as_str().unwrap() {
                "invalid" => DateError::Invalid,
                "timezone_unavailable" => DateError::LocalTimezoneUnavailable,
                "unsupported" => DateError::UnsupportedFormat,
                _ => panic!("unsupported fixture"),
            };
            assert_eq!(result, Err(expected), "{case}");
        }
    }
}

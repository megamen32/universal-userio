use super::*;
use serde_json::{json, Map, Value};

#[test]
fn exact_legacy_inbox_descriptor_reference() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../tests/fixtures/inbox_attachment_descriptors.json"
    ))
    .unwrap();
    for case in cases {
        let got: Vec<_> = normalize(case.get("raw"))
            .unwrap()
            .into_iter()
            .map(|descriptor| {
                let mut value = Map::new();
                value.insert("idx".to_owned(), json!(descriptor.idx));
                for (key, opaque) in descriptor.fields {
                    value.insert(key.to_owned(), opaque.clone());
                }
                if let Some(size) = descriptor.size_decimal {
                    value.insert("size_decimal".to_owned(), json!(size));
                }
                Value::Object(value)
            })
            .collect();
        assert_eq!(json!(got), case["expected"], "{case}");
    }
}

#[test]
fn very_large_numeric_size_requires_exact_type_and_lexeme() {
    let huge = json!([{"size": 1.0e30}]);
    assert_eq!(
        normalize(Some(&huge)),
        Err(DescriptorError::UnsupportedNumericSize)
    );
    let exact = json!([{"size":"1000000000000000000000000000000"}]);
    assert_eq!(
        normalize(Some(&exact)).unwrap()[0].size_decimal.as_deref(),
        Some("1000000000000000000000000000000")
    );
    let invalid = json!([{"size":"9".repeat(4301)}]);
    assert_eq!(normalize(Some(&invalid)).unwrap()[0].size_decimal, None);
}

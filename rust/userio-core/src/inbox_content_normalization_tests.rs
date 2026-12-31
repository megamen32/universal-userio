use super::*;
use crate::{inbox_attachment_descriptors, inbox_envelope_metadata};
use serde_json::{json, Value};

fn normalized(
    source: &str,
    body: Option<&Value>,
    attachments: &Value,
) -> Result<String, DecodeError> {
    let metadata = inbox_envelope_metadata::decode(
        &json!({
            "schema":"universal.inbox.message.v1","source":source,
            "message_id":"fictional-id","sender":"fictional-sender"
        }),
        100.0,
    )
    .unwrap();
    let descriptors = inbox_attachment_descriptors::normalize(Some(attachments)).unwrap();
    normalize(&metadata, body, &descriptors)
}

#[test]
fn exact_legacy_content_reference() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../tests/fixtures/inbox_content_normalization.json"
    ))
    .unwrap();
    for case in cases {
        let got = normalized(
            case["source"].as_str().unwrap(),
            case.get("body"),
            &case["attachments"],
        )
        .unwrap();
        assert_eq!(got, case["expected"].as_str().unwrap(), "{case}");
    }
}

#[test]
fn exact_codepoint_cap_only_on_changed_content() {
    let transcript = "🦊".repeat(65_540);
    let voice = json!([{"kind":"voice","transcript":transcript}]);
    assert_eq!(
        normalized("telegram", Some(&json!("[voice]")), &voice).unwrap(),
        "🦊".repeat(65_536)
    );
    let body = json!("🦊".repeat(65_540));
    assert_eq!(
        normalized("telegram", Some(&body), &json!([])).unwrap(),
        "🦊".repeat(65_540)
    );
    let already = json!(format!("before{}after", "🦊".repeat(65_540)));
    assert_eq!(
        normalized("telegram", Some(&already), &voice).unwrap(),
        already.as_str().unwrap()
    );
}

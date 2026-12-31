use super::*;
use serde_json::Value;
#[test]
fn actual_legacy_retained_contact_check_fixture() {
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/retained_contact_check.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let raw = &case["scope"];
        let scope = ContactCheckScope {
            owner: raw["owner"].as_str().unwrap(),
            account: raw["account"].as_str().unwrap(),
            channel: raw["channel"].as_str().unwrap(),
            conversation: raw["conversation"].as_str().unwrap(),
            peer: raw["peer"].as_str().unwrap(),
            kind: raw["kind"].as_str().unwrap(),
        };
        let pages = case["pages"].as_array().unwrap();
        let calls = case["calls"].as_array().unwrap();
        let mut count = 0;
        let result = retained_contact_check(
            scope,
            case["limit"].as_u64().unwrap() as usize,
            case["max_pages"].as_u64().unwrap() as usize,
            case["checked_at"].as_f64().unwrap(),
            |cursor, limit| {
                assert_eq!(calls[count]["cursor"], cursor);
                assert_eq!(calls[count]["limit"], limit);
                let page = pages[count].clone();
                count += 1;
                if page.is_null() {
                    Err(ContactPageError::Unavailable)
                } else {
                    Ok(page)
                }
            },
        )
        .unwrap();
        assert_eq!(count, calls.len(), "{}", case["name"]);
        assert_eq!(result, case["expected"], "{}", case["name"]);
        assert_ne!(result["status"], "NOT_CONTACTED");
        assert!(!result.to_string().contains("fixture body must not appear"));
    }
}

#[test]
fn retained_only_never_converts_unverified_provider_or_denial_into_absence() {
    let scope = ContactCheckScope {
        owner: "fixture-owner",
        account: "sms:fixture",
        channel: "sms",
        conversation: "fixture-chat",
        peer: "fixture-peer",
        kind: "direct",
    };
    let provider = retained_contact_check(scope, 1, 1, 1.0, |_, _| {
        Ok(serde_json::json!({
            "account_ref":"sms:fixture","conversation_id":"fixture-chat",
            "mode":"provider","fresh":true,"partial":false,"exhausted":true,
            "projection_complete":true,"coverage":"accessible_provider_history",
            "messages":[],"next_cursor":"","provider_read_acknowledged":false
        }))
    })
    .unwrap();
    assert_eq!(provider["status"], "UNKNOWN");
    assert_eq!(provider["reason"], "history_scope_or_receipt_invalid");
    assert_eq!(provider["coverage"]["exhausted"], false);
    assert_eq!(
        retained_contact_check(scope, 1, 1, 1.0, |_, _| Err(ContactPageError::Denied(
            "history_not_allowed"
        ))),
        Err(ContactPageError::Denied("history_not_allowed"))
    );
    for (limit, max_pages, expected) in [
        (0, 1, "limit_must_be_1_to_100"),
        (101, 1, "limit_must_be_1_to_100"),
        (1, 0, "max_pages_must_be_1_to_10"),
        (1, 11, "max_pages_must_be_1_to_10"),
    ] {
        assert_eq!(
            retained_contact_check(scope, limit, max_pages, 1.0, |_, _| panic!(
                "invalid request fetched history"
            )),
            Err(ContactPageError::Invalid(expected))
        );
    }
}

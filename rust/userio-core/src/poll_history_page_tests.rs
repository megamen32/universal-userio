use super::{PollObservation, PollObservationScope};
use serde_json::{json, Value};

fn scope<'a>(message_id: &'a str, provider_message_id: &'a str) -> PollObservationScope<'a> {
    PollObservationScope {
        user_id: "fixture-owner",
        account_ref: "telegram:123",
        conversation_id: "fixture-chat",
        peer_id: "42",
        channel: "telegram",
        message_id,
        provider_message_id,
    }
}

fn row(s: PollObservationScope<'_>) -> Value {
    json!({
        "source": {"account_ref":s.account_ref,"conversation_id":s.conversation_id,
            "peer_id":s.peer_id,"channel":s.channel,"message_id":s.message_id,
            "provider_message_id":s.provider_message_id,"direction":"incoming",
            "thread_id":"","reply_to_provider_message_id":""},
        "author":{"id":"fixture-author"},
        "text":"private body not retained by poll decoder",
        "at":1700000001,"media":[{"provider_ref":"private-media"}],
        "poll":{"question":"Choose","options":[{"text":"zero","votes":0},
            {"text":"unknown","votes":null}],"total_voters":null}
    })
}

fn page(rows: Vec<Value>) -> Value {
    json!({"messages":rows,"next_cursor":"opaque","partial":false,
        "more_stored":true,"page_limit":10})
}

#[test]
fn provider_page_retains_only_current_aggregates_with_caller_receipt_time() {
    let a = scope("legacy-message-id", "77");
    let b = scope("other-legacy-id", "78");
    let c = scope("third-id", "79");
    let mut no_poll = row(b);
    no_poll.as_object_mut().unwrap().remove("poll");
    let mut known = row(c);
    known["poll"]["total_voters"] = json!(0);
    let response = page(vec![row(a), no_poll, known]);
    let received_at = json!(1700000100.25);
    let expected = [a, b, c];
    let observations =
        PollObservation::decode_provider_page(&expected, &response, &received_at, 10).unwrap();
    assert_eq!(observations.len(), 2);
    assert_eq!(observations[0].scope(), a);
    assert_eq!(observations[1].scope(), c);
    assert_eq!(observations[0].aggregate()["options"][0]["votes"], 0);
    assert!(observations[0].aggregate()["options"][1]["votes"].is_null());
    assert!(observations[0].aggregate()["total_voters"].is_null());
    assert_eq!(observations[1].aggregate()["total_voters"], 0);
    let record = observations[0].record();
    assert_eq!(record["observed_at"], received_at);
    assert_eq!(record["message_at"], 1700000001);
    assert_eq!(record.as_object().unwrap().len(), 4);
    let encoded = record.to_string();
    for forbidden in ["fixture-author", "private body", "private-media", "opaque"] {
        assert!(!encoded.contains(forbidden));
    }
}

#[test]
fn rejects_entire_page_on_wrong_binding_duplicate_or_malformed_poll() {
    let a = scope("legacy-a", "77");
    let b = scope("legacy-b", "78");
    let time = json!(1700000100);
    for changed in [
        ("account_ref", "telegram:foreign"),
        ("conversation_id", "foreign"),
        ("peer_id", "99"),
        ("message_id", "wrong-local"),
        ("provider_message_id", "wrong-native"),
        ("channel", "matrix"),
    ] {
        let mut bad = row(b);
        bad["source"][changed.0] = json!(changed.1);
        assert!(PollObservation::decode_provider_page(
            &[a, b],
            &page(vec![row(a), bad]),
            &time,
            10
        )
        .is_err());
    }
    let foreign = PollObservationScope {
        user_id: "another-owner",
        ..b
    };
    assert!(PollObservation::decode_provider_page(
        &[a, foreign],
        &page(vec![row(a), row(foreign)]),
        &time,
        10
    )
    .is_err());
    let alias = scope("different-local-spelling", "77");
    assert!(PollObservation::decode_provider_page(
        &[a, alias],
        &page(vec![row(a), row(alias)]),
        &time,
        10
    )
    .is_err());
    let duplicate = scope("legacy-a", "78");
    assert!(PollObservation::decode_provider_page(
        &[a, duplicate],
        &page(vec![row(a), row(duplicate)]),
        &time,
        10
    )
    .is_err());
    let mut bad = row(b);
    bad["poll"]["voter_ids"] = json!(["never-retain"]);
    assert!(
        PollObservation::decode_provider_page(&[a, b], &page(vec![row(a), bad]), &time, 10)
            .is_err()
    );
    let mut bad = row(b);
    bad["poll"] = Value::Null;
    assert!(
        PollObservation::decode_provider_page(&[a, b], &page(vec![row(a), bad]), &time, 10)
            .is_err()
    );
    let mut bad = row(b);
    bad.as_object_mut().unwrap().remove("poll");
    bad["at"] = json!("invalid");
    assert!(
        PollObservation::decode_provider_page(&[a, b], &page(vec![row(a), bad]), &time, 10)
            .is_err()
    );
}

#[test]
fn page_shape_and_exact_expected_row_set_are_mandatory() {
    let a = scope("legacy-a", "77");
    let b = scope("legacy-b", "78");
    let time = json!(1700000100);
    let valid = page(vec![row(a), row(b)]);
    assert!(PollObservation::decode_provider_page(&[a], &valid, &time, 10).is_err());
    assert!(PollObservation::decode_provider_page(&[b, a], &valid, &time, 10).is_err());
    for bad_time in [json!(null), json!(false), json!(0), json!("1700000100")] {
        assert!(PollObservation::decode_provider_page(&[a, b], &valid, &bad_time, 10).is_err());
    }
    for limit in [0, 1, 101] {
        assert!(PollObservation::decode_provider_page(&[a, b], &valid, &time, limit).is_err());
    }
    let mut mirror = valid.clone();
    mirror["observed_at"] = json!(1700000099);
    assert!(PollObservation::decode_provider_page(&[a, b], &mirror, &time, 10).is_err());
    let mut invalid = valid.clone();
    invalid["page_limit"] = json!(1);
    assert!(PollObservation::decode_provider_page(&[a, b], &invalid, &time, 10).is_err());
    let empty = page(vec![]);
    assert!(
        PollObservation::decode_provider_page(&[], &empty, &time, 10)
            .unwrap()
            .is_empty()
    );
}

use super::*;
use serde_json::json;

fn entries() -> Vec<Registration> {
    parse_config(&json!([
        {"user_id":"fictional-a","account_ref":"fictional-passive","token_file":"fixture-a"},
        {"user_id":"fictional-b","account_ref":"fictional-archive","token_file":"fixture-b",
          "scope":"phone-archive-v1","source_node":"server-44","peer_refs":[format!("phone:v1:{}","a".repeat(64))]}
    ]).to_string()).unwrap()
}
fn startup<'a>(entries: &'a [Registration]) -> Vec<StartupObservation<'a>> {
    entries
        .iter()
        .zip([" fixture-only-a\n", "fixture-only-b"])
        .map(|(entry, secret)| StartupObservation {
            entry,
            file_text: Some(secret),
            stored_token_conflict: Some(false),
            outbound_conflict: Some(false),
        })
        .collect()
}
fn current<'a>(entries: &'a [Registration]) -> Vec<CurrentObservation<'a>> {
    entries
        .iter()
        .zip(["fixture-only-a", "fixture-only-b"])
        .map(|(entry, secret)| CurrentObservation {
            entry,
            file_text: Some(secret),
        })
        .collect()
}

#[test]
fn exact_config_shapes_and_collision_observations_are_mandatory() {
    let entries = entries();
    assert!(parse_config("[]").unwrap().is_empty());
    assert!(
        parse_config(r#"[{"user_id":"a","account_ref":"b","token_file":"x","extra":true}]"#)
            .is_err()
    );
    assert!(parse_config(r#"[{"user_id":"a","account_ref":"b","token_file":"x","scope":"phone-archive-v1","source_node":"server-44","peer_refs":[]}]"#).is_err());
    let mut observed = startup(&entries);
    assert!(validate_startup(&entries, &observed, "fixture-service").is_ok());
    assert!(matches!(
        validate_startup(&entries, &observed, "fixture-only-a"),
        Err(InboundError::CredentialConflict)
    ));
    observed[1].file_text = Some("fixture-only-a");
    assert!(matches!(
        validate_startup(&entries, &observed, "fixture-service"),
        Err(InboundError::CredentialConflict)
    ));
    observed[1].file_text = Some("fixture-only-b");
    observed[1].stored_token_conflict = Some(true);
    assert!(matches!(
        validate_startup(&entries, &observed, "fixture-service"),
        Err(InboundError::CredentialConflict)
    ));
    observed[1].stored_token_conflict = Some(false);
    observed[1].outbound_conflict = None;
    assert!(matches!(
        validate_startup(&entries, &observed, "fixture-service"),
        Err(InboundError::CredentialUnavailable)
    ));
    observed[1].outbound_conflict = Some(true);
    assert!(matches!(
        validate_startup(&entries, &observed, "fixture-service"),
        Err(InboundError::CredentialConflict)
    ));
}

#[test]
fn exact_matching_never_admits_normal_owner_or_archive_effect() {
    let entries = entries();
    let checked = validate_startup(&entries, &startup(&entries), "fixture-service").unwrap();
    let mut current = current(&entries);
    assert!(matches!(
        classify(
            &checked,
            &current,
            Some("Bearer fixture-only-a"),
            "GET",
            "/v1/conversations"
        )
        .unwrap(),
        InboundGate::InboundDenied
    ));
    assert!(
        matches!(classify(&checked,&current,Some("Bearer fixture-only-a"),"POST","/v1/messages").unwrap(),InboundGate::PassiveValidationRequired(e) if std::ptr::eq(e,&entries[0]))
    );
    assert!(matches!(
        classify(
            &checked,
            &current,
            Some("Bearer fixture-only-b"),
            "POST",
            "/v1/messages"
        )
        .unwrap(),
        InboundGate::InboundDenied
    ));
    assert!(
        matches!(classify(&checked,&current,Some("Bearer fixture-only-b"),"POST","/v1/internal/phone-archives").unwrap(),InboundGate::ArchiveValidationRequired(e) if std::ptr::eq(e,&entries[1]))
    );
    assert!(matches!(
        classify(
            &checked,
            &current,
            Some("Bearer fixture-only-a"),
            "POST",
            "/v1/internal/phone-archives"
        )
        .unwrap(),
        InboundGate::ArchiveDenied
    ));
    assert!(matches!(
        classify(
            &checked,
            &current,
            Some("bearer fixture-only-a"),
            "GET",
            "/v1/conversations"
        )
        .unwrap(),
        InboundGate::NotMatched
    ));
    assert!(matches!(
        classify(
            &checked,
            &current,
            Some("Bearer fixture-only-a "),
            "GET",
            "/v1/conversations"
        )
        .unwrap(),
        InboundGate::NotMatched
    ));
    assert!(matches!(
        classify(
            &checked,
            &current,
            Some("Bearer фикстура"),
            "GET",
            "/v1/conversations"
        )
        .unwrap(),
        InboundGate::NotMatched
    ));
    // Current file rotation can duplicate a match; the restricted gate must
    // refuse ambiguity, never pick the first account or normal owner.
    current[1].file_text = Some("fixture-only-a");
    assert!(matches!(
        classify(
            &checked,
            &current,
            Some("Bearer fixture-only-a"),
            "POST",
            "/v1/messages"
        )
        .unwrap(),
        InboundGate::InboundDenied
    ));
    current[1].entry = &entries[0];
    assert!(matches!(
        classify(
            &checked,
            &current,
            Some("Bearer fixture-only-a"),
            "GET",
            "/v1/conversations"
        ),
        Err(InboundError::ObservationMismatch)
    ));
}

#[test]
fn incomplete_current_observations_cannot_classify_or_fall_back() {
    let entries = entries();
    let checked = validate_startup(&entries, &startup(&entries), "fixture-service").unwrap();
    let mut current = current(&entries);
    for (raw, expected) in [
        (None, InboundError::CredentialUnavailable),
        (Some(""), InboundError::CredentialConflict),
        (Some("not a token"), InboundError::CredentialConflict),
    ] {
        current[1].file_text = raw;
        for header in [
            None,
            Some("Bearer fictional-unmatched"),
            Some("Bearer fixture-only-a"),
        ] {
            assert!(matches!(
                classify(&checked, &current, header, "POST", "/v1/messages"),
                Err(error) if error == expected
            ));
        }
    }
}

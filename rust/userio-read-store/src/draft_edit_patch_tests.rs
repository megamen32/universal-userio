use super::*;
use crate::AdmittedOwner;

const NOW: f64 = 300000.0;

#[test]
fn legacy_patch_envelope_after_actual_disposable_edit_effect() {
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/draft_edit_effect_cases.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let mut fixture = super::super::tests::fixture(case);
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        let authority = AdmittedDraftExpiry::for_synthetic_fixture(&owner);
        let raw = "/v1/drafts/fixture-draft/?ignored=1";
        let request = VerifiedDraftPatch {
            admitted: AdmittedDraftEdit {
                owner: &owner,
                draft_id: "fixture-draft",
            },
            method: "PATCH",
            raw_target: raw,
        };
        let value = json!({"body":case["body"]});
        let payload = BoundPayload {
            request: &request,
            payload: Payload::Decoded(&value),
        };
        let expiry = BoundExpiry {
            request: &request,
            expiry: &authority,
        };
        let observed = compose_draft_patch(
            &mut DraftEditEffect {
                fixture: &mut fixture,
            },
            "PATCH",
            raw,
            Some(&request),
            Some(&payload),
            Some(&expiry),
            NOW,
        );
        let expected = &case["expected"]["response"];
        let expected_reply = if expected["ok"] == true {
            OwnerGetReply::Handled {
                status: 200,
                body: json!({"id":expected["draft"]["id"],"status":expected["draft"]["status"],"body":expected["draft"]["body"]}),
            }
        } else {
            match expected["error_type"].as_str().unwrap() {
                "KeyError" => error(404, "'draft not found'"),
                "ValueError" if expected["error"] == "draft body is required" => {
                    error(400, "draft id and body are required")
                }
                "ValueError" => error(400, expected["error"].as_str().unwrap()),
                "IntegrityError" => error(502, EDIT_UNCONFIRMED),
                _ => panic!("unexpected fixture error"),
            }
        };
        assert_eq!(observed, expected_reply, "{}", case["name"]);
        assert!(fixture.connection.is_autocommit());
        assert_eq!(
            json!(super::super::tests::drafts(&fixture.connection, "owner-a")),
            case["expected"]["owner_drafts"],
            "{}",
            case["name"]
        );
        assert_eq!(
            json!(super::super::tests::drafts(&fixture.connection, "owner-b")),
            json!([[
                "fixture-draft",
                "foreign body",
                "proposed",
                "foreign receipt"
            ]])
        );
    }
}

#[test]
fn verified_target_and_bound_body_expiry_required_before_any_effect() {
    let case = json!({"target_status":"proposed","target_created_at":40801});
    let mut fixture = super::super::tests::fixture(&case);
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let foreign = AdmittedOwner::from_admission("owner-b").unwrap();
    let authority = AdmittedDraftExpiry::for_synthetic_fixture(&owner);
    let foreign_authority = AdmittedDraftExpiry::for_synthetic_fixture(&foreign);
    let raw = "/v1/drafts/fixture-draft";
    let request = VerifiedDraftPatch {
        admitted: AdmittedDraftEdit {
            owner: &owner,
            draft_id: "fixture-draft",
        },
        method: "PATCH",
        raw_target: raw,
    };
    let other = VerifiedDraftPatch {
        admitted: AdmittedDraftEdit {
            owner: &owner,
            draft_id: "fixture-draft",
        },
        method: "PATCH",
        raw_target: raw,
    };
    let value = json!({"body":"new body"});
    let payload = BoundPayload {
        request: &request,
        payload: Payload::Decoded(&value),
    };
    let expiry = BoundExpiry {
        request: &request,
        expiry: &authority,
    };
    let wrong_expiry = BoundExpiry {
        request: &request,
        expiry: &foreign_authority,
    };
    let original = super::super::tests::drafts(&fixture.connection, "owner-a");
    let mut effect = DraftEditEffect {
        fixture: &mut fixture,
    };
    assert_eq!(
        compose_draft_patch(&mut effect, "PATCH", raw, None, None, None, NOW),
        error(503, "draft edit unavailable")
    );
    assert_eq!(
        compose_draft_patch(
            &mut effect,
            "GET",
            raw,
            Some(&request),
            Some(&payload),
            Some(&expiry),
            NOW
        ),
        error(405, "method not allowed")
    );
    assert_eq!(
        compose_draft_patch(
            &mut effect,
            "PATCH",
            "/v1/drafts/other",
            Some(&request),
            Some(&payload),
            Some(&expiry),
            NOW
        ),
        error(403, "forbidden")
    );
    assert_eq!(
        compose_draft_patch(
            &mut effect,
            "PATCH",
            raw,
            Some(&other),
            Some(&payload),
            Some(&expiry),
            NOW
        ),
        error(403, "forbidden")
    );
    let other_payload = BoundPayload {
        request: &other,
        payload: Payload::Decoded(&value),
    };
    assert_eq!(
        compose_draft_patch(
            &mut effect,
            "PATCH",
            raw,
            Some(&other),
            Some(&other_payload),
            Some(&expiry),
            NOW
        ),
        error(403, "forbidden")
    );
    assert_eq!(
        compose_draft_patch(
            &mut effect,
            "PATCH",
            raw,
            Some(&request),
            Some(&payload),
            Some(&wrong_expiry),
            NOW
        ),
        error(403, "forbidden")
    );
    assert_eq!(
        compose_draft_patch(
            &mut effect,
            "PATCH",
            raw,
            Some(&request),
            Some(&payload),
            None,
            NOW
        ),
        error(503, "draft expiry unavailable")
    );
    let blank = json!({"body":" \u{1c}\n"});
    let blank_payload = BoundPayload {
        request: &request,
        payload: Payload::Decoded(&blank),
    };
    assert_eq!(
        compose_draft_patch(
            &mut effect,
            "PATCH",
            raw,
            Some(&request),
            Some(&blank_payload),
            None,
            NOW
        ),
        error(400, "draft id and body are required")
    );
    let bad_payload = BoundPayload {
        request: &request,
        payload: Payload::InvalidJson,
    };
    assert_eq!(
        compose_draft_patch(
            &mut effect,
            "PATCH",
            raw,
            Some(&request),
            Some(&bad_payload),
            None,
            NOW
        ),
        error(400, "invalid JSON")
    );
    let unavailable = BoundPayload {
        request: &request,
        payload: Payload::Unavailable,
    };
    assert_eq!(
        compose_draft_patch(
            &mut effect,
            "PATCH",
            raw,
            Some(&request),
            Some(&unavailable),
            None,
            NOW
        ),
        error(503, "draft edit unavailable")
    );
    assert_eq!(
        super::super::tests::drafts(&fixture.connection, "owner-a"),
        original
    );
}

#[test]
fn raw_encoded_id_is_not_decoded_and_supported_body_coercions_exact() {
    let case = json!({"target_status":"proposed","target_created_at":40801});
    let mut fixture = super::super::tests::fixture(&case);
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let authority = AdmittedDraftExpiry::for_synthetic_fixture(&owner);
    let raw = "/v1/drafts/%66ixture-draft";
    let request = VerifiedDraftPatch {
        admitted: AdmittedDraftEdit {
            owner: &owner,
            draft_id: "%66ixture-draft",
        },
        method: "PATCH",
        raw_target: raw,
    };
    let value = json!({"body":"new body"});
    let payload = BoundPayload {
        request: &request,
        payload: Payload::Decoded(&value),
    };
    let expiry = BoundExpiry {
        request: &request,
        expiry: &authority,
    };
    assert_eq!(
        compose_draft_patch(
            &mut DraftEditEffect {
                fixture: &mut fixture
            },
            "PATCH",
            raw,
            Some(&request),
            Some(&payload),
            Some(&expiry),
            NOW
        ),
        error(404, "'draft not found'")
    );
    for (value, expected) in [
        (json!({}), ""),
        (json!({"body":false}), ""),
        (json!({"body":true}), "True"),
        (json!({"body":123}), "123"),
        (json!({"body":0.0}), ""),
        (json!({"body":[]}), ""),
        (json!({"body":{}}), ""),
        (json!({"body":"  text  "}), "  text  "),
    ] {
        assert_eq!(body_text(&value).unwrap(), expected);
    }
    for value in [
        json!({"body":1.5}),
        json!({"body":["fictional"]}),
        json!({"body":{"a":1}}),
    ] {
        assert_eq!(
            body_text(&value),
            Err(error(400, "unsupported draft body type"))
        );
    }
}

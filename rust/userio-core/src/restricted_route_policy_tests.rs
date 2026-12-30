use super::*;
use serde_json::{json, Value};

fn principal(mask: u64) -> PrincipalRestrictions {
    PrincipalRestrictions {
        meeting_recorder: mask & 1 != 0,
        messenger_accounts_present: mask & 2 != 0,
        read_only: mask & 4 != 0,
    }
}

fn expected() -> Value {
    serde_json::from_str(include_str!(
        "../tests/fixtures/restricted_route_policy.json"
    ))
    .unwrap()
}

#[test]
fn legacy_http_gate_matrix_preserves_denial_order() {
    let fixture = expected();
    let masks = fixture["masks"].as_array().unwrap();
    let stages = [
        ("GetOuter", HttpRestrictionStage::GetOuter),
        ("GetAuthenticated", HttpRestrictionStage::GetAuthenticated),
        ("PostOuter", HttpRestrictionStage::PostOuter),
        ("PatchOuter", HttpRestrictionStage::PatchOuter),
        ("DeleteOuter", HttpRestrictionStage::DeleteOuter),
    ];
    for (stage_name, stage) in stages {
        for row in fixture["http"][stage_name].as_array().unwrap() {
            let path = row[0].as_str().unwrap();
            let outcomes = row[1].as_array().unwrap();
            assert_eq!(outcomes.len(), masks.len());
            for (mask, want) in masks.iter().zip(outcomes) {
                let p = mask.as_u64().map(principal);
                let actual = match restrict_http(stage, path, p.as_ref()) {
                    GateDecision::ContinueToNextGate => Value::Null,
                    GateDecision::Reject { status, error } => json!([status, error]),
                };
                assert_eq!(&actual, want, "{stage_name} {path} mask={mask}");
            }
        }
    }
}

#[test]
fn legacy_mcp_restriction_tail_and_tool_sets() {
    let fixture = expected();
    let mut read = READ_ONLY_TOOLS.to_vec();
    read.sort_unstable();
    let mut meeting = MEETING_RECORDING_TOOLS.to_vec();
    meeting.sort_unstable();
    assert_eq!(json!(read), fixture["read_only_tools"]);
    assert_eq!(json!(meeting), fixture["meeting_recording_tools"]);
    for row in fixture["mcp"].as_array().unwrap() {
        let name = row[0].as_str().unwrap();
        let outcomes = row[1].as_array().unwrap();
        assert_eq!(outcomes.len(), 8);
        for (mask, want) in outcomes.iter().enumerate() {
            let actual = restrict_mcp_tail(&principal(mask as u64), name);
            assert_eq!(json!(actual), *want, "{name} mask={mask}");
        }
    }
}

#[test]
fn missing_principal_is_not_an_authenticated_get() {
    assert_eq!(
        restrict_http(HttpRestrictionStage::GetAuthenticated, "/v1/accounts", None),
        GateDecision::Reject {
            status: 401,
            error: "unauthorized"
        }
    );
    // The outer stage is not admission. A later gate is always required.
    assert_eq!(
        restrict_http(HttpRestrictionStage::GetOuter, "/v1/accounts", None),
        GateDecision::ContinueToNextGate
    );
}


#[test]
fn stored_scope_negative_bridge_matches_existing_complete_legacy_matrix() {
    use StoredRestrictionScope::*;
    let fixture = expected();
    let masks = fixture["masks"].as_array().unwrap();
    let profiles = [
        (PersonalFull, 0),
        (PersonalReadOnly, 4),
        (LegacyTelegramAdmin, 6),
        (MessengerActions, 2),
        (MeetingRecorder, 1),
        (ScopedMessenger, 2),
        (OAuthUserio, 0),
    ];
    let stages = [
        ("GetOuter", StoredHttpStage::GetOuter),
        ("GetAuthenticated", StoredHttpStage::GetAuthenticated),
        ("PostOuter", StoredHttpStage::PostOuter),
        ("PatchOuter", StoredHttpStage::PatchOuter),
        ("DeleteOuter", StoredHttpStage::DeleteOuter),
    ];
    for (stage_name, stage) in stages {
        for row in fixture["http"][stage_name].as_array().unwrap() {
            let path = row[0].as_str().unwrap();
            let outcomes = row[1].as_array().unwrap();
            for (profile, mask) in profiles {
                let index = masks.iter().position(|m| m.as_u64() == Some(mask)).unwrap();
                let actual = match observe_stored_http_refusal(profile, stage, path) {
                    RestrictionRefusalObservation::Refused(refusal) => {
                        json!([refusal.status, refusal.error])
                    }
                    RestrictionRefusalObservation::NoRefusalObserved => Value::Null,
                };
                assert_eq!(actual, outcomes[index], "{stage_name} {path} mask={mask}");
            }
        }
    }
    for row in fixture["mcp"].as_array().unwrap() {
        let tool = row[0].as_str().unwrap();
        let outcomes = row[1].as_array().unwrap();
        for (profile, mask) in profiles {
            let actual = match observe_stored_mcp_refusal(profile, tool) {
                RestrictionRefusalObservation::Refused(reason) => json!(reason),
                RestrictionRefusalObservation::NoRefusalObserved => Value::Null,
            };
            assert_eq!(actual, outcomes[mask as usize], "{tool} mask={mask}");
        }
    }
}

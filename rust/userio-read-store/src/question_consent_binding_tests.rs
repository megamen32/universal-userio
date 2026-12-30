use super::*;
use serde_json::Value;

#[test]
fn exact_legacy_binding_and_each_moved_component() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/question_consent_binding.json"
    )).unwrap();
    let cases = fixture["cases"].as_array().unwrap();
    let key = fixture["key"].as_str().unwrap().as_bytes();
    let original = cases[0]["expected"].as_str().unwrap();
    let facts = CurrentOwnerFacts { default_user_id: "fictional-owner", send_enabled: true };
    for case in cases {
        let session = InteractiveSession {
            session: case["session"].as_str().unwrap(),
            user_id: "fictional-owner", role: "owner", service_account: false, read_only: false,
            messenger_accounts_present: false, messenger_grants_present: false,
        };
        let row = &case["snapshot"];
        let snap = ConsentSnapshot {
            action_id: row["action_id"].as_str().unwrap(),
            action_hash: row["action_hash"].as_str().unwrap(),
            body_sha256: row["body_sha256"].as_str().unwrap(),
            question_id: row["question_id"].as_str().unwrap(),
            epoch: row["epoch"].as_i64().unwrap(),
        };
        let check = |tag: &str| verify_binding(Some(&session), Some(&facts), Some(key), Some(&snap), tag);
        assert_eq!(check(case["expected"].as_str().unwrap()),
                   Ok(GateProgress::ContinueToRevalidateAndRecord));
        assert_eq!(check(original).is_ok(), case["original_valid"].as_bool().unwrap());
        let uppercase = original.to_uppercase();
        for malformed in ["", "not-a-tag", uppercase.as_str(), "é"] {
            assert_eq!(check(malformed), Err(GateRefusal::ApprovalSessionCsrfInvalid));
        }
        assert_eq!(verify_binding(Some(&session), Some(&facts), None, Some(&snap), original),
                   Err(GateRefusal::BindingUnavailable));
        assert_eq!(verify_binding(Some(&session), Some(&facts), Some(key), None, original),
                   Err(GateRefusal::BindingUnavailable));
    }
}

#[test]
fn interactive_current_unrestricted_owner_is_only_a_next_gate() {
    let mut session = InteractiveSession {
        session: "fictional-session", user_id: "fictional-owner", role: "owner",
        service_account: false, read_only: false, messenger_accounts_present: false,
        messenger_grants_present: false,
    };
    let mut facts = CurrentOwnerFacts { default_user_id: "fictional-owner", send_enabled: true };
    assert_eq!(check_owner(None, Some(&facts)), Err(GateRefusal::InteractiveOwnerSessionRequired));
    assert_eq!(check_owner(Some(&session), None), Err(GateRefusal::BindingUnavailable));
    assert_eq!(check_owner(Some(&session), Some(&facts)), Ok(GateProgress::ContinueToConsentSnapshot));
    session.service_account = true;
    assert_eq!(check_owner(Some(&session), Some(&facts)), Err(GateRefusal::InteractiveOwnerSessionRequired));
    session.service_account = false;
    session.read_only = true;
    assert_eq!(check_owner(Some(&session), Some(&facts)), Err(GateRefusal::InteractiveOwnerSessionRequired));
    session.read_only = false;
    session.role = "user";
    assert_eq!(check_owner(Some(&session), Some(&facts)), Err(GateRefusal::InteractiveOwnerSessionRequired));
    session.role = "owner";
    facts.default_user_id = "other-fictional-owner";
    assert_eq!(check_owner(Some(&session), Some(&facts)), Err(GateRefusal::InteractiveOwnerApprovalRequired));
    facts.default_user_id = "fictional-owner";
    session.messenger_accounts_present = true;
    assert_eq!(check_owner(Some(&session), Some(&facts)), Err(GateRefusal::UnrestrictedOwnerSessionRequired));
    session.messenger_accounts_present = false;
    session.messenger_grants_present = true;
    assert_eq!(check_owner(Some(&session), Some(&facts)), Err(GateRefusal::UnrestrictedOwnerSessionRequired));
    session.messenger_grants_present = false;
    facts.send_enabled = false;
    assert_eq!(check_owner(Some(&session), Some(&facts)), Err(GateRefusal::CurrentSendGrantRequired));
}

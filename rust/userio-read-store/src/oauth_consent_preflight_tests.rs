use super::*;
use serde_json::{json, Value};

fn request() -> ValidatedRequest<'static> {
    ValidatedRequest {
        client_id: "fictional-client",
        redirect_uri: "https://fixture.invalid/callback?a=1",
        scope: "userio",
        state: "fictional state & é",
        code_challenge: None,
        code_challenge_method: "",
    }
}

fn display_session(signed_in: bool) -> SessionObservation<'static> {
    if signed_in {
        SessionObservation::Verified(VerifiedDisplaySession { username: "fictional <name>" })
    } else {
        SessionObservation::NoMatch
    }
}

fn invalid_request() -> ProtocolError {
    ProtocolError {
        error: "unsupported_response_type",
        description: "response_type must be code",
        status: 400,
    }
}

#[test]
fn legacy_display_only_fields_and_signed_in_selection() {
    let witness: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/oauth_consent_preflight.json"
    )).unwrap();
    for row in witness["display"].as_array().unwrap() {
        let signed_in = row["signed_in"].as_bool().unwrap();
        let GetPlan::DisplayOnly(plan) = presentation(
            RequestObservation::Validated(request()), display_session(signed_in)
        ) else {
            panic!("expected display only");
        };
        assert_eq!(plan.status, 200);
        assert_eq!(json!(plan.hidden_fields), row["hidden"]);
        let (show_login, display_name) = match plan.identity {
            FormIdentity::ShowExistingLoginOptions => (true, Value::Null),
            FormIdentity::DisplayVerifiedUsername(name) => (false, json!(name)),
        };
        assert_eq!(json!(show_login), row["show_login"]);
        assert_eq!(display_name, row["display_name"]);
        if plan.show_signup_continuation {
            assert_eq!(json!(plan.hidden_fields), row["signup_fields"]);
        } else {
            assert!(row["signup_fields"].is_null());
        }
    }
}

#[test]
fn post_order_matches_legacy_before_actual_trusted_effects() {
    let witness: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/oauth_consent_preflight.json"
    )).unwrap();
    for row in witness["post"].as_array().unwrap() {
        let request = if row["valid_request"] == true {
            RequestObservation::Validated(request())
        } else {
            RequestObservation::Refused(invalid_request())
        };
        let result = post_preflight(request, row["consent"].as_str(),
                                    display_session(row["session"].as_bool().unwrap()));
        let actual = match result {
            PostPlan::Refuse(error) => json!({"error": [error.error, error.description, error.status]}),
            PostPlan::ContinueToExistingCredentialValidation => json!({"next": "credential_validation"}),
            PostPlan::ContinueToTrustedSessionCheck => json!({"next": "trusted_session_check"}),
            PostPlan::Unavailable => panic!("fixture input was resolved"),
        };
        assert_eq!(actual, row["outcome"]);
    }
}

#[test]
fn unverified_or_missing_dependency_never_becomes_display_or_fallback() {
    assert_eq!(
        presentation(RequestObservation::Unavailable, display_session(true)),
        GetPlan::Unavailable
    );
    assert_eq!(
        presentation(RequestObservation::Validated(request()), SessionObservation::Unavailable),
        GetPlan::Unavailable
    );
    assert_eq!(
        presentation(RequestObservation::Refused(invalid_request()), SessionObservation::Unavailable),
        GetPlan::Refuse(invalid_request())
    );
    assert_eq!(
        post_preflight(RequestObservation::Unavailable, Some("allow"), display_session(true)),
        PostPlan::Unavailable
    );
    assert_eq!(
        post_preflight(RequestObservation::Validated(request()), Some("allow"), SessionObservation::Unavailable),
        PostPlan::Unavailable
    );
    assert_eq!(
        post_preflight(RequestObservation::Validated(request()), None, SessionObservation::Unavailable),
        PostPlan::Refuse(CONSENT_REQUIRED)
    );
}

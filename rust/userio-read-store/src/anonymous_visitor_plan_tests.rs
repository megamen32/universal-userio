use super::*;
use serde_json::Value;

fn fixture() -> Value {
    serde_json::from_str(include_str!(
        "../tests/fixtures/anonymous_visitor_plan.json"
    ))
    .unwrap()
}

fn headers(case: &Value) -> Vec<&str> {
    case["headers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect()
}

#[test]
fn configured_host_membership_matches_valid_legacy_authorities_and_never_widens() {
    for case in fixture()["host_cases"].as_array().unwrap() {
        let config = AutoAccountHosts::from_explicit_config(case["config"].as_str().unwrap());
        let allowed = config.allows(&headers(case));
        assert_eq!(
            allowed,
            case["allowed"].as_bool().unwrap(),
            "{}",
            case["name"]
        );
        if allowed {
            assert!(
                case["legacy_enabled"].as_bool().unwrap(),
                "{}",
                case["name"]
            );
        }
    }
}

#[test]
fn immutable_visitor_plan_retains_host_cache_cookie_and_lookup_order() {
    use VisitorLookupOutcome::*;
    use VisitorRequestStep::*;
    use VisitorStoreStep::*;
    let synthetic_generated = "G".repeat(43);
    for case in fixture()["request_cases"].as_array().unwrap() {
        let config = AutoAccountHosts::from_explicit_config(case["config"].as_str().unwrap());
        let plan = plan_visitor_request(
            &config,
            &headers(case),
            case["cached"].as_bool().unwrap(),
            case["decoded"].as_str(),
        );
        assert_eq!(
            format!("{:?}", plan.step()),
            case["step"].as_str().unwrap(),
            "{}",
            case["name"]
        );
        let lookup = match plan.step() {
            DisabledByHost | ReuseRequestCache => {
                assert!(plan.plan_lookup(None).is_none());
                assert!(plan.plan_lookup(Some(&synthetic_generated)).is_none());
                None
            }
            LookupUsingValidCookie => {
                // A fresh-token assertion cannot override the existing cookie.
                assert!(plan.plan_lookup(Some(&synthetic_generated)).is_none());
                let lookup = plan.plan_lookup(None).unwrap();
                assert!(!lookup.new_cookie_required());
                Some(lookup)
            }
            NeedFreshOpaqueToken => {
                assert!(plan.plan_lookup(None).is_none());
                assert!(plan.plan_lookup(Some("invalid")).is_none());
                let lookup = plan.plan_lookup(Some(&synthetic_generated)).unwrap();
                assert!(lookup.new_cookie_required());
                Some(lookup)
            }
        };
        if let Some(lookup) = lookup {
            assert_eq!(
                lookup.after_lookup(ExistingMapping),
                RefreshExistingLastSeen
            );
            assert_eq!(
                lookup.after_lookup(NoMapping),
                InsertAnonymousAndSessionAtomically
            );
            assert_eq!(lookup.after_lookup(Unavailable), StopUnavailable);
        }
    }
    assert_eq!(VISITOR_COOKIE_NAME, "userio_visitor");
    assert_eq!(VISITOR_COOKIE_MAX_AGE, 365 * 24 * 60 * 60);
    assert_eq!(VISITOR_COOKIE_PATH, "/");
}

#[test]
fn store_token_validation_matches_separate_python_trim_and_ascii_regex() {
    for case in fixture()["store_tokens"].as_array().unwrap() {
        assert_eq!(
            valid_store_visitor_token(case["value"].as_str().unwrap()),
            case["valid"].as_bool().unwrap(),
            "{}",
            case["name"]
        );
    }
    let cookie = "A".repeat(43);
    assert!(valid_decoded_visitor_cookie(&cookie));
    assert!(!valid_decoded_visitor_cookie(&format!(" {cookie} ")));
}

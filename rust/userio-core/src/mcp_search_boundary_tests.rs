use super::*;
use serde_json::json;

fn boolean(v: &Value, key: &str, default: bool) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(default)
}

#[test]
fn actual_legacy_transport_and_restriction_observations() {
    let cases: Value =
        serde_json::from_str(include_str!("../tests/fixtures/mcp_search_boundary.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let request = &case["request"];
        let p = &case["principal"];
        let expected = &case["legacy_expected"];
        let restrictions = PrincipalRestrictions {
            meeting_recorder: boolean(p, "meeting", false),
            messenger_accounts_present: boolean(p, "messenger", false),
            read_only: boolean(p, "read_only", false),
        };
        let principal = PrincipalObservation {
            restrictions,
            service_account: boolean(p, "service", false),
            messenger_grants_present: false,
            direct_owner_verified: true,
        };
        let raw = &request["params"]["arguments"];
        let normalized = expected
            .get("next_gate")
            .map(|v| &v["arguments"])
            .unwrap_or(raw);
        let mut ignored_fields = Vec::new();
        if let (Some(raw), Some(normalized)) = (raw.as_object(), normalized.as_object()) {
            ignored_fields.extend(raw.keys().filter(|k| !normalized.contains_key(*k)).cloned());
            ignored_fields.sort_unstable();
        }
        let transport = if expected["tool_error"]
            .as_str()
            .is_some_and(|s| s.starts_with("field "))
        {
            TransportObservation::Rejected
        } else {
            TransportObservation::Verified {
                request,
                arguments: normalized,
                ignored_fields: &ignored_fields,
            }
        };
        let ignored: BTreeSet<String> = expected["next_gate"]["ignored"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect();
        let receipt = VerifiedDispatchObservation {
            request,
            outer: OuterObservation::VerifiedNoInboundAndOriginAllowed,
            outer_restrictions: Some(&restrictions),
            authenticated: Some(&principal),
            transport,
            capabilities: Some(CapabilityObservation {
                principal: &principal,
                request,
                read: boolean(p, "read", true),
                download: false,
            }),
            observed_ignored: Some(&ignored),
        };
        let decision = check_mcp_search_dispatch(request, Some(&receipt));
        match decision {
            SearchDispatchDecision::ContinueToNextGate(next) => {
                assert!(expected.get("next_gate").is_some());
                assert!(!principal.service_account);
                assert!(std::ptr::eq(next.request, request));
                assert!(std::ptr::eq(next.principal, &principal));
                assert_eq!(next.arguments, &expected["next_gate"]["arguments"]);
                assert_eq!(json!(next.ignored_chats), expected["next_gate"]["ignored"]);
                assert_eq!(next.ignored_fields, ignored_fields);
                assert!(!next.download); // no new download grant from search
                assert_eq!(next.arguments["scope"], "message");
                assert_eq!(next.arguments["mode"], "text");
                assert_eq!(next.arguments["match_type"], "exact");
            }
            SearchDispatchDecision::Refused(error) => assert_eq!(expected["tool_error"], error),
            SearchDispatchDecision::InvalidRequest => assert_eq!(expected["rpc_error"], -32600),
            SearchDispatchDecision::InvalidParams => assert_eq!(expected["rpc_error"], -32602),
            SearchDispatchDecision::Notification => assert_eq!(expected["notification"], true),
            SearchDispatchDecision::TransportRejected => assert!(expected["tool_error"]
                .as_str()
                .is_some_and(|s| s.starts_with("field "))),
            SearchDispatchDecision::Unsupported => {
                assert!(expected.get("next_gate").is_some());
                assert!(
                    principal.service_account
                        || normalized["scope"] != "message"
                        || normalized["mode"] != "text"
                );
            }
            SearchDispatchDecision::Unavailable => panic!("unexpected unavailable {case:?}"),
        }
        assert!(matches!(
            check_mcp_search_dispatch(&request.clone(), Some(&receipt)),
            SearchDispatchDecision::Unavailable
        ));
        assert!(matches!(
            check_mcp_search_dispatch(request, None),
            SearchDispatchDecision::Unavailable
        ));
    }
}

#[test]
fn absent_or_foreign_receipts_never_become_search_admission() {
    let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":TOOL,"arguments":{"query":"alpha beta","scope":"message","mode":"text","match_type":"exact","ignored_chats":["chat"]}}});
    let args = &request["params"]["arguments"];
    let restrictions = PrincipalRestrictions {
        meeting_recorder: false,
        messenger_accounts_present: false,
        read_only: false,
    };
    let principal = PrincipalObservation {
        restrictions,
        service_account: false,
        messenger_grants_present: false,
        direct_owner_verified: true,
    };
    let foreign = PrincipalObservation {
        restrictions,
        service_account: false,
        messenger_grants_present: false,
        direct_owner_verified: true,
    };
    let ignored = BTreeSet::from(["chat".to_owned()]);
    let empty = BTreeSet::new();
    let mut observation = VerifiedDispatchObservation {
        request: &request,
        outer: OuterObservation::VerifiedNoInboundAndOriginAllowed,
        outer_restrictions: Some(&restrictions),
        authenticated: Some(&principal),
        transport: TransportObservation::Verified {
            request: &request,
            arguments: args,
            ignored_fields: &[],
        },
        capabilities: Some(CapabilityObservation {
            principal: &principal,
            request: &request,
            read: true,
            download: true,
        }),
        observed_ignored: Some(&ignored),
    };
    assert!(matches!(
        check_mcp_search_dispatch(&request, Some(&observation)),
        SearchDispatchDecision::ContinueToNextGate(_)
    ));
    observation.outer = OuterObservation::InboundDenied;
    assert!(matches!(
        check_mcp_search_dispatch(&request, Some(&observation)),
        SearchDispatchDecision::Refused("inbound_scope_denied")
    ));
    observation.outer = OuterObservation::OriginDenied;
    assert!(matches!(
        check_mcp_search_dispatch(&request, Some(&observation)),
        SearchDispatchDecision::Refused("origin_not_allowed")
    ));
    observation.outer = OuterObservation::Unverified;
    assert!(matches!(
        check_mcp_search_dispatch(&request, Some(&observation)),
        SearchDispatchDecision::Unavailable
    ));
    observation.outer = OuterObservation::VerifiedNoInboundAndOriginAllowed;
    observation.authenticated = None;
    assert!(matches!(
        check_mcp_search_dispatch(&request, Some(&observation)),
        SearchDispatchDecision::Refused("unauthorized")
    ));
    observation.authenticated = Some(&principal);
    observation.transport = TransportObservation::Unverified;
    assert!(matches!(
        check_mcp_search_dispatch(&request, Some(&observation)),
        SearchDispatchDecision::Unavailable
    ));
    observation.transport = TransportObservation::Verified {
        request: &request,
        arguments: args,
        ignored_fields: &[],
    };
    observation.capabilities = Some(CapabilityObservation {
        principal: &foreign,
        request: &request,
        read: true,
        download: true,
    });
    assert!(matches!(
        check_mcp_search_dispatch(&request, Some(&observation)),
        SearchDispatchDecision::Unavailable
    ));
    observation.capabilities = Some(CapabilityObservation {
        principal: &principal,
        request: &request,
        read: true,
        download: true,
    });
    observation.observed_ignored = Some(&empty);
    assert!(matches!(
        check_mcp_search_dispatch(&request, Some(&observation)),
        SearchDispatchDecision::Unavailable
    ));
    observation.observed_ignored = None;
    assert!(matches!(
        check_mcp_search_dispatch(&request, Some(&observation)),
        SearchDispatchDecision::Unavailable
    ));
    let delegated = PrincipalObservation {
        restrictions,
        messenger_grants_present: true,
        service_account: false,
        direct_owner_verified: false,
    };
    observation.authenticated = Some(&delegated);
    assert!(matches!(
        check_mcp_search_dispatch(&request, Some(&observation)),
        SearchDispatchDecision::Unsupported
    ));
}

use super::*;
use serde_json::Value;

fn mask(read: bool) -> VerifiedCapabilityMask {
    VerifiedCapabilityMask {
        read,
        send: false,
        download: true,
    }
}
fn direct<'a, 'r>(
    owner: &'a AdmittedOwner<'a>,
    target: VerifiedOwnerTarget<'r>,
    read: bool,
) -> VerifiedReadAdmission<'a, 'r> {
    VerifiedReadAdmission::from_verified(VerifiedReadDecision::DirectOwner {
        owner,
        capabilities: mask(read),
        target,
    })
    .expect("test-only admitted owner")
}
fn refusal(decision: VerifiedReadDecision<'_, '_>) -> OwnerGetReply {
    match VerifiedReadAdmission::from_verified(decision) {
        Err(response) => response,
        Ok(_) => panic!("a refusal became an admitted owner"),
    }
}

#[test]
fn existing_python_outer_order_and_direct_route_preconditions() {
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/verified_read_admission.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let name = case["case"].as_str().unwrap();
        let kind = case["route"].as_str().unwrap();
        let old_error = case["legacy_error"].as_str();
        let outer = match old_error {
            Some("inbound_scope_denied") => Some(VerifiedOuterRefusal::InboundScope),
            Some("meeting_recording_scope_only") => {
                Some(VerifiedOuterRefusal::MeetingRecorderScope)
            }
            Some("messenger_scope_only") => Some(VerifiedOuterRefusal::MessengerScope),
            Some("unauthorized") => Some(VerifiedOuterRefusal::Unauthorized),
            _ => None,
        };
        if let Some(reason) = outer {
            assert_eq!(
                refusal(VerifiedReadDecision::Refused(reason)),
                response(case["status"].as_u64().unwrap() as u16, old_error.unwrap()),
                "{name}"
            );
            continue;
        }
        if case["read_only"] == true {
            assert!(old_error.is_none());
            assert_eq!(
                refusal(VerifiedReadDecision::UnsupportedLegacy),
                response(
                    case["native_status"].as_u64().unwrap() as u16,
                    case["native_error"].as_str().unwrap()
                ),
                "{name}"
            );
            continue;
        }
        let query = [("limit", "invalid")];
        let raw = "/v1/conversations/fixture/phone-history";
        let target = match kind {
            "accounts" => VerifiedOwnerTarget::Accounts { query: &query },
            "conversations" => VerifiedOwnerTarget::Conversations { query: &query },
            "phone" => VerifiedOwnerTarget::PhoneHistory {
                raw_path: raw,
                decoded_conversation: Some("fixture"),
                query: &query,
            },
            "runtime" => VerifiedOwnerTarget::Runtime,
            _ => panic!("unsupported fixture"),
        };
        let read = case["read"].as_bool().unwrap();
        let gate = direct(&owner, target, read);
        let got = match kind {
            "accounts" => {
                let accounts = gate.admit_accounts_route(&query).unwrap();
                assert!(std::ptr::eq(accounts.owner, &owner));
                assert_eq!(
                    (
                        accounts.read,
                        accounts.send,
                        accounts.download,
                        accounts.read_only
                    ),
                    (read, false, true, false)
                );
                None
            }
            "runtime" => {
                gate.admit_runtime_metadata_get("GET", "/v1/runtime")
                    .unwrap();
                None
            }
            "conversations" | "phone" => {
                let result = if kind == "phone" {
                    gate.admit_phone_route(raw, &query)
                } else {
                    gate.admit_conversation_list(&query)
                };
                match result {
                    Ok(admitted) => {
                        assert!(std::ptr::eq(admitted, &owner));
                        None
                    }
                    Err(OwnerReadError::ReadCapabilityDisabled) => Some("read_capability_disabled"),
                    _ => panic!("unexpected refusal"),
                }
            }
            _ => unreachable!(),
        };
        assert_eq!(got, old_error, "{name}");
    }
}

#[test]
fn exact_scope_binding_does_not_transfer_to_other_routes_or_phone_selection() {
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let query = [("before", "x"), ("limit", "2")];
    let path = "/v1/conversations/fixture/phone-history";
    let gate = direct(
        &owner,
        VerifiedOwnerTarget::PhoneHistory {
            raw_path: path,
            decoded_conversation: Some("fixture"),
            query: &query,
        },
        true,
    );
    assert!(matches!(
        gate.admit_accounts_route(&query),
        Err(OwnerReadError::Denied)
    ));
    assert!(matches!(
        gate.admit_conversation_list(&query),
        Err(OwnerReadError::Denied)
    ));
    assert!(gate
        .admit_runtime_metadata_get("GET", "/v1/runtime")
        .is_err());
    assert!(matches!(
        gate.admit_phone_route("/v1/conversations/other/phone-history", &query),
        Err(OwnerReadError::Denied)
    ));
    assert!(matches!(
        gate.admit_phone_route(path, &[("limit", "2"), ("before", "x")]),
        Err(OwnerReadError::Denied)
    ));
    assert!(std::ptr::eq(
        gate.admit_phone_route(path, &query).unwrap(),
        &owner
    ));
    for id in ["other", "fixture%2fother"] {
        assert!(matches!(
            gate.admit_owner_read(&OwnerReadRequest::PhoneHistory {
                conversation_id: id,
                decoded_query: &query
            }),
            Err(OwnerReadError::Denied)
        ));
    }
    assert!(matches!(
        gate.admit_owner_read(&OwnerReadRequest::Cursor {
            conversation_id: "fixture",
            message_id: "x"
        }),
        Err(OwnerReadError::Denied)
    ));
    let exact = OwnerReadRequest::PhoneHistory {
        conversation_id: "fixture",
        decoded_query: &query,
    };
    assert!(std::ptr::eq(gate.admit_owner_read(&exact).unwrap(), &owner));
    let unknown = direct(
        &owner,
        VerifiedOwnerTarget::PhoneHistory {
            raw_path: path,
            decoded_conversation: None,
            query: &query,
        },
        true,
    );
    assert!(matches!(
        unknown.admit_owner_read(&exact),
        Err(OwnerReadError::Denied)
    ));
}

#[test]
fn absent_or_unsupported_outer_authority_refuses_without_owner() {
    assert_eq!(
        refusal(VerifiedReadDecision::Unavailable),
        response(503, "read service unavailable")
    );
    assert_eq!(
        refusal(VerifiedReadDecision::UnsupportedLegacy),
        response(403, "forbidden")
    );
    assert_eq!(
        refusal(VerifiedReadDecision::Refused(
            VerifiedOuterRefusal::ReadOnlyToken
        )),
        response(403, "read_only_token")
    );
}

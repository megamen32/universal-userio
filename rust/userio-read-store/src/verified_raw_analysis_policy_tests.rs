use super::*;
use crate::{
    conversations::ConversationListRow,
    owner_read_router::{ListEffectError, ListRowEnrichment},
    phone_history_handler::{PhoneAudioOutput, PhoneHistoryEffectError},
    verified_read_admission::{VerifiedCapabilityMask, VerifiedOwnerTarget},
    AdmittedOwner, ReadStore,
};
use rusqlite::Connection;
use serde_json::Value;

struct NoEnrichment;

impl ConversationListEffects for NoEnrichment {
    fn complete_list(
        &self,
        _: &AdmittedOwner<'_>,
        _: &[ConversationListRow],
    ) -> Result<Vec<ListRowEnrichment>, ListEffectError> {
        panic!("direct analysis policy must not invoke list effects");
    }
}

impl PhoneHistoryEffects for NoEnrichment {
    fn complete_conversation_and_audio(
        &self,
        _: &AdmittedOwner<'_>,
        _: &str,
        _: &[Value],
    ) -> Result<Vec<PhoneAudioOutput>, PhoneHistoryEffectError> {
        panic!("direct analysis policy must not invoke phone effects");
    }
}

fn mask(read: bool) -> VerifiedCapabilityMask {
    VerifiedCapabilityMask {
        read,
        send: false,
        download: false,
    }
}

fn fixture() -> ReadStore {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../tests/fixtures/workspace_chat_policy.sql"))
        .unwrap();
    db.execute_batch(include_str!("../tests/fixtures/owner_analysis_policy_rows.sql"))
        .unwrap();
    db.execute_batch("PRAGMA query_only=ON").unwrap();
    ReadStore { connection: db }
}

#[test]
fn exact_existing_direct_analysis_policy_through_verified_raw_fact() {
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/owner_analysis_policy_route.json"
    )).unwrap();
    let store = fixture();
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let effects = NoEnrichment;
    for case in cases.as_array().unwrap() {
        let pairs: Vec<_> = case["pairs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|pair| (pair[0].as_str().unwrap(), pair[1].as_str().unwrap()))
            .collect();
        let raw = case["raw"].as_str().unwrap();
        let fact = VerifiedRawReadFact::from_existing_authority(
            "GET",
            raw,
            VerifiedReadDecision::DirectOwner {
                owner: &owner,
                capabilities: mask(case["read"].as_bool().unwrap()),
                target: VerifiedOwnerTarget::AnalysisPolicy {
                    raw_path: case["path"].as_str().unwrap(),
                    decoded_conversation: case["decoded"].as_str(),
                    query: &pairs,
                },
            },
        );
        let reply = serve_verified_raw_read(
            "GET",
            raw,
            Some(fact),
            Some(OwnerRouteDependencies {
                store: &store,
                list: &effects,
                phone: &effects,
            }),
            None,
        );
        assert_eq!(
            reply,
            OwnerGetReply::Handled {
                status: case["python_response"]["status"].as_u64().unwrap() as u16,
                body: case["python_response"]["body"].clone(),
            },
            "{}",
            case["name"]
        );
    }
}

#[test]
fn direct_policy_refuses_mismatched_selection_and_disabled_read_before_database() {
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    // Missing schema distinguishes a database attempt (500) from refusal.
    let store = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    let effects = NoEnrichment;
    let path = "/v1/conversations/fixture-chat/analysis-policy";
    let raw = "/v1/conversations/fixture-chat/analysis-policy?ignored=1";
    let bound = [("ignored", "1")];
    let wrong = [("ignored", "2")];
    let run = |raw, target, read| {
        let fact = VerifiedRawReadFact::from_existing_authority(
            "GET",
            raw,
            VerifiedReadDecision::DirectOwner {
                owner: &owner,
                capabilities: mask(read),
                target,
            },
        );
        serve_verified_raw_read(
            "GET",
            raw,
            Some(fact),
            Some(OwnerRouteDependencies {
                store: &store,
                list: &effects,
                phone: &effects,
            }),
            None,
        )
    };
    assert_eq!(
        run(raw, VerifiedOwnerTarget::Conversations { query: &bound }, true),
        error(403, "forbidden")
    );
    for (raw_path, decoded_conversation, query) in [
        ("/v1/conversations/other/analysis-policy", Some("fixture-chat"), bound.as_slice()),
        (path, Some("other"), bound.as_slice()),
        (path, None, bound.as_slice()),
        (path, Some("fixture-chat"), wrong.as_slice()),
    ] {
        assert_eq!(
            run(raw, VerifiedOwnerTarget::AnalysisPolicy {
                raw_path, decoded_conversation, query,
            }, true),
            error(403, "forbidden")
        );
    }
    let malformed = "/v1/conversations//analysis-policy";
    assert_eq!(
        run(malformed, VerifiedOwnerTarget::AnalysisPolicy {
            raw_path: malformed, decoded_conversation: None, query: &[],
        }, false),
        error(403, "read_capability_disabled")
    );
    assert_eq!(
        run(raw, VerifiedOwnerTarget::AnalysisPolicy {
            raw_path: path, decoded_conversation: Some("fixture-chat"), query: &bound,
        }, true),
        error(500, "analysis policy unavailable")
    );
    let phone = "/v1/conversations/fixture-chat/phone-history";
    assert_eq!(
        run(phone, VerifiedOwnerTarget::AnalysisPolicy {
            raw_path: phone, decoded_conversation: Some("fixture-chat"), query: &[],
        }, true),
        error(403, "forbidden")
    );
}

#[test]
fn malformed_selected_id_and_unverified_direct_store_read_fail_closed() {
    use crate::{workspace_chat_policy::ReadCapabilityFact,
                workspace_chat_policy_reader::WorkspacePolicyReadError};
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let store = fixture();
    // The existing Python store raises ValueError here, outside its GET
    // KeyError mapping; the private candidate refuses it explicitly.
    let effects = NoEnrichment;
    let raw = "/v1/conversations//analysis-policy";
    let fact = VerifiedRawReadFact::from_existing_authority(
        "GET", raw, VerifiedReadDecision::DirectOwner {
            owner: &owner,
            capabilities: mask(true),
            target: VerifiedOwnerTarget::AnalysisPolicy {
                raw_path: raw, decoded_conversation: Some(""), query: &[],
            },
        },
    );
    assert_eq!(
        serve_verified_raw_read(
            "GET", raw, Some(fact),
            Some(OwnerRouteDependencies {
                store: &store, list: &effects, phone: &effects,
            }),
            None,
        ),
        error(400, "invalid conversation_id")
    );
    assert!(matches!(
        store.workspace_policy_for_conversation_id(&owner, "", ReadCapabilityFact::Unverified),
        Err(WorkspacePolicyReadError::Projection(
            crate::workspace_chat_policy::WorkspaceProjectionError::ReadCapabilityUnverified
        ))
    ));
}

#[test]
fn dynamic_policy_wire_matches_actual_python_fixture_through_verified_read() {
    use super::private_read_response_parts::{
        serve_verified_read_response_parts, ReadResponseProjection, ResponseParts,
    };
    use crate::verified_read_admission::outer_refusal_envelope::OrdinaryGetObservations;
    let fixture: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/owner_analysis_policy_wire.json"
    ))
    .unwrap();
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../tests/fixtures/workspace_chat_policy.sql"))
        .unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/owner_analysis_policy_rows.sql"
    ))
    .unwrap();
    db.execute(
        "UPDATE conversations SET sender=?1 WHERE user_id='fixture-owner' AND id='fixture-chat'",
        [fixture["chat_name"].as_str().unwrap()],
    )
    .unwrap();
    db.execute_batch("PRAGMA query_only=ON").unwrap();
    let store = ReadStore { connection: db };
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let effects = NoEnrichment;
    for case in fixture["cases"].as_array().unwrap() {
        let pairs: Vec<_> = case["pairs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|pair| (pair[0].as_str().unwrap(), pair[1].as_str().unwrap()))
            .collect();
        let raw = case["raw"].as_str().unwrap();
        let fact = VerifiedRawReadFact::from_existing_authority(
            "GET",
            raw,
            VerifiedReadDecision::DirectOwner {
                owner: &owner,
                capabilities: mask(case["read"].as_bool().unwrap()),
                target: VerifiedOwnerTarget::AnalysisPolicy {
                    raw_path: case["path"].as_str().unwrap(),
                    decoded_conversation: case["decoded"].as_str(),
                    query: &pairs,
                },
            },
        );
        let body = case["wire"]["body"].as_str().unwrap().as_bytes().to_vec();
        assert_eq!(
            serve_verified_read_response_parts(
                "GET",
                raw,
                Some(fact),
                &OrdinaryGetObservations::fictional_complete(raw),
                Some(OwnerRouteDependencies {
                    store: &store,
                    list: &effects,
                    phone: &effects
                }),
                None,
            ),
            ReadResponseProjection::Response(ResponseParts {
                status: case["wire"]["status"].as_u64().unwrap() as u16,
                headers: vec![
                    ("Content-Type", "application/json; charset=utf-8".into()),
                    ("Content-Length", body.len().to_string())
                ],
                body,
            }),
            "{}",
            case["name"]
        );
    }
}

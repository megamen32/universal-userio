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
        panic!("send preference must not invoke list effects");
    }
}

impl PhoneHistoryEffects for NoEnrichment {
    fn complete_conversation_and_audio(
        &self,
        _: &AdmittedOwner<'_>,
        _: &str,
        _: &[Value],
    ) -> Result<Vec<PhoneAudioOutput>, PhoneHistoryEffectError> {
        panic!("send preference must not invoke phone effects");
    }
}

fn mask(read: bool, send: bool) -> VerifiedCapabilityMask {
    VerifiedCapabilityMask {
        read,
        send,
        download: false,
    }
}

#[test]
fn legacy_send_status_through_verified_owner_fact_only() {
    let fixture: Value =
        serde_json::from_str(include_str!("../tests/fixtures/owner_send_preference.json")).unwrap();
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../tests/fixtures/owner_send_preference.sql"))
        .unwrap();
    let store = ReadStore { connection: db };
    let effects = NoEnrichment;
    for case in fixture.as_array().unwrap() {
        let raw = format!("/v1/preferences/send?{}", case["query"].as_str().unwrap());
        let pairs: Vec<_> = case["pairs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|pair| (pair[0].as_str().unwrap(), pair[1].as_str().unwrap()))
            .collect();
        let owner = AdmittedOwner::from_admission(case["owner"].as_str().unwrap()).unwrap();
        let fact = VerifiedRawReadFact::from_existing_authority(
            "GET",
            &raw,
            VerifiedReadDecision::DirectOwner {
                owner: &owner,
                capabilities: mask(
                    case["read"].as_bool().unwrap(),
                    case["send"].as_bool().unwrap(),
                ),
                target: VerifiedOwnerTarget::SendPreference { query: &pairs },
            },
        );
        let reply = serve_verified_raw_read(
            "GET",
            &raw,
            Some(fact),
            Some(OwnerRouteDependencies {
                store: &store,
                list: &effects,
                phone: &effects,
            }),
            None,
        );
        // Display the persisted preference even when the admitted capability
        // mask is false. This response never changes the authority decision.
        assert_eq!(
            reply,
            OwnerGetReply::Handled {
                status: 200,
                body: serde_json::json!({"send_enabled":case["send_enabled"]}),
            }
        );
    }
}

#[test]
fn send_status_refuses_wrong_target_or_scope_before_sql() {
    let owner = AdmittedOwner::from_admission("fixture-default").unwrap();
    // Missing table distinguishes an admitted SQL failure from a refusal.
    let store = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    let effects = NoEnrichment;
    let bound = [("ignored", "1")];
    let wrong = [("ignored", "2")];
    let raw = "/v1/preferences/send?ignored=1";
    let reply = |request_method, request_raw, fact_raw, target| {
        let fact = VerifiedRawReadFact::from_existing_authority(
            "GET",
            fact_raw,
            VerifiedReadDecision::DirectOwner {
                owner: &owner,
                capabilities: mask(true, false),
                target,
            },
        );
        serve_verified_raw_read(
            request_method,
            request_raw,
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
        reply(
            "GET",
            raw,
            raw,
            VerifiedOwnerTarget::AiPreference { query: &bound }
        ),
        error(403, "forbidden")
    );
    assert_eq!(
        reply(
            "GET",
            raw,
            raw,
            VerifiedOwnerTarget::SendPreference { query: &wrong }
        ),
        error(403, "forbidden")
    );
    assert_eq!(
        reply(
            "GET",
            raw,
            "/v1/preferences/send?ignored=2",
            VerifiedOwnerTarget::SendPreference { query: &bound }
        ),
        error(403, "forbidden")
    );
    assert_eq!(
        reply(
            "GET",
            "/v1/preferences/ai?ignored=1",
            "/v1/preferences/ai?ignored=1",
            VerifiedOwnerTarget::SendPreference { query: &bound }
        ),
        error(403, "forbidden")
    );
    assert_eq!(
        reply(
            "POST",
            raw,
            raw,
            VerifiedOwnerTarget::SendPreference { query: &bound }
        ),
        error(405, "method not allowed")
    );
    assert_eq!(
        reply(
            "GET",
            raw,
            raw,
            VerifiedOwnerTarget::SendPreference { query: &bound }
        ),
        error(500, "send preference unavailable")
    );
    assert_eq!(
        serve_verified_raw_read(
            "GET",
            raw,
            None,
            Some(OwnerRouteDependencies {
                store: &store,
                list: &effects,
                phone: &effects
            }),
            None,
        ),
        error(503, "read service unavailable")
    );
}

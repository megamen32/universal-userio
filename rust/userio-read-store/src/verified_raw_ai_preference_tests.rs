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
        panic!("AI preference must not invoke list effects");
    }
}

impl PhoneHistoryEffects for NoEnrichment {
    fn complete_conversation_and_audio(
        &self,
        _: &AdmittedOwner<'_>,
        _: &str,
        _: &[Value],
    ) -> Result<Vec<PhoneAudioOutput>, PhoneHistoryEffectError> {
        panic!("AI preference must not invoke phone effects");
    }
}

fn mask(read: bool) -> VerifiedCapabilityMask {
    VerifiedCapabilityMask {
        read,
        send: false,
        download: false,
    }
}

#[test]
fn exact_old_ai_preference_through_verified_raw_fact() {
    let fixture: Value =
        serde_json::from_str(include_str!("../tests/fixtures/owner_ai_preference.json"))
            .unwrap();
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../tests/fixtures/owner_ai_preference.sql"))
        .unwrap();
    let store = ReadStore { connection: db };
    let effects = NoEnrichment;
    for case in fixture.as_array().unwrap() {
        let raw = format!("/v1/preferences/ai?{}", case["query"].as_str().unwrap());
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
                capabilities: mask(case["read"].as_bool().unwrap()),
                target: VerifiedOwnerTarget::AiPreference { query: &pairs },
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
        assert_eq!(
            reply,
            OwnerGetReply::Handled {
                status: 200,
                body: serde_json::json!({"paused": case["paused"]}),
            }
        );
    }
}

#[test]
fn ai_preference_refuses_wrong_scope_before_storage() {
    let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
    // Missing table distinguishes an actual SQL read (500) from refusal.
    let store = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    let effects = NoEnrichment;
    let bound = [("ignored", "1")];
    let wrong = [("ignored", "2")];
    let reply = |raw, target| {
        let fact = VerifiedRawReadFact::from_existing_authority(
            "GET",
            raw,
            VerifiedReadDecision::DirectOwner {
                owner: &owner,
                capabilities: mask(true),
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
    let raw = "/v1/preferences/ai?ignored=1";
    assert_eq!(
        reply(raw, VerifiedOwnerTarget::ReadingPreference { query: &bound }),
        error(403, "forbidden")
    );
    assert_eq!(
        reply(raw, VerifiedOwnerTarget::AiPreference { query: &wrong }),
        error(403, "forbidden")
    );
    assert_eq!(
        reply(
            "/v1/preferences/reading?ignored=1",
            VerifiedOwnerTarget::AiPreference { query: &bound }
        ),
        error(403, "forbidden")
    );
    assert_eq!(
        reply(raw, VerifiedOwnerTarget::AiPreference { query: &bound }),
        error(500, "AI preference unavailable")
    );
}

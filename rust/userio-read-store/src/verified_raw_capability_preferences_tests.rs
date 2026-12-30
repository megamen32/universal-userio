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
        panic!("capability preferences must not invoke list effects");
    }
}

impl PhoneHistoryEffects for NoEnrichment {
    fn complete_conversation_and_audio(
        &self,
        _: &AdmittedOwner<'_>,
        _: &str,
        _: &[Value],
    ) -> Result<Vec<PhoneAudioOutput>, PhoneHistoryEffectError> {
        panic!("capability preferences must not invoke phone effects");
    }
}

#[test]
fn legacy_capability_display_with_mismatched_verified_mask_only_reads_preferences() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/owner_capability_preferences.json"
    ))
    .unwrap();
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/owner_capability_preferences.sql"
    ))
    .unwrap();
    db.execute_batch("PRAGMA query_only=ON").unwrap();
    let store = ReadStore { connection: db };
    let effects = NoEnrichment;
    for case in fixture.as_array().unwrap() {
        let raw = format!(
            "/v1/preferences/capabilities?{}",
            case["query"].as_str().unwrap()
        );
        let pairs: Vec<_> = case["pairs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|pair| (pair[0].as_str().unwrap(), pair[1].as_str().unwrap()))
            .collect();
        let owner = AdmittedOwner::from_admission(case["owner"].as_str().unwrap()).unwrap();
        let mask = VerifiedCapabilityMask {
            read: case["mask"]["read"].as_bool().unwrap(),
            send: case["mask"]["send"].as_bool().unwrap(),
            download: case["mask"]["download"].as_bool().unwrap(),
        };
        let fact = VerifiedRawReadFact::from_existing_authority(
            "GET",
            &raw,
            VerifiedReadDecision::DirectOwner {
                owner: &owner,
                capabilities: mask,
                target: VerifiedOwnerTarget::CapabilityPreferences { query: &pairs },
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
                body: serde_json::json!({"capabilities":case["capabilities"]}),
            }
        );
        use super::private_read_response_parts::{
            serve_verified_read_response_parts, ReadResponseProjection, ResponseParts,
        };
        use crate::verified_read_admission::outer_refusal_envelope::OrdinaryGetObservations;
        let fact = VerifiedRawReadFact::from_existing_authority(
            "GET",
            &raw,
            VerifiedReadDecision::DirectOwner {
                owner: &owner,
                capabilities: mask,
                target: VerifiedOwnerTarget::CapabilityPreferences { query: &pairs },
            },
        );
        let expected = &case["capabilities"];
        let body = format!(
            "{{\"capabilities\": {{\"read\": {}, \"subscribe\": {}, \"download\": {}, \"send\": {}}}}}",
            expected["read"].as_bool().unwrap(), expected["subscribe"].as_bool().unwrap(),
            expected["download"].as_bool().unwrap(), expected["send"].as_bool().unwrap(),
        ).into_bytes();
        assert_eq!(
            serve_verified_read_response_parts(
                "GET",
                &raw,
                Some(fact),
                &OrdinaryGetObservations::fictional_complete(&raw),
                Some(OwnerRouteDependencies {
                    store: &store,
                    list: &effects,
                    phone: &effects
                }),
                None,
            ),
            ReadResponseProjection::Response(ResponseParts {
                status: 200,
                headers: vec![
                    ("Content-Type", "application/json; charset=utf-8".into()),
                    ("Content-Length", body.len().to_string())
                ],
                body,
            })
        );
        let wrong = VerifiedRawReadFact::from_existing_authority(
            "GET",
            &raw,
            VerifiedReadDecision::DirectOwner {
                owner: &owner,
                capabilities: mask,
                target: VerifiedOwnerTarget::SendPreference { query: &pairs },
            },
        );
        assert_eq!(
            serve_verified_read_response_parts(
                "GET",
                &raw,
                Some(wrong),
                &OrdinaryGetObservations::fictional_complete(&raw),
                Some(OwnerRouteDependencies {
                    store: &store,
                    list: &effects,
                    phone: &effects
                }),
                None,
            ),
            ReadResponseProjection::Unavailable
        );
    }
}

#[test]
fn capability_preferences_refuse_wrong_scope_and_method_before_sql() {
    let owner = AdmittedOwner::from_admission("fixture-default").unwrap();
    // Missing table distinguishes an admitted SQL failure from a refusal.
    let store = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    let effects = NoEnrichment;
    let bound = [("ignored", "1")];
    let wrong = [("ignored", "2")];
    let raw = "/v1/preferences/capabilities?ignored=1";
    let reply = |request_method, request_raw, fact_raw, target| {
        let fact = VerifiedRawReadFact::from_existing_authority(
            "GET",
            fact_raw,
            VerifiedReadDecision::DirectOwner {
                owner: &owner,
                capabilities: VerifiedCapabilityMask {
                    read: false,
                    send: false,
                    download: false,
                },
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
            VerifiedOwnerTarget::SendPreference { query: &bound }
        ),
        error(403, "forbidden")
    );
    assert_eq!(
        reply(
            "GET",
            raw,
            raw,
            VerifiedOwnerTarget::CapabilityPreferences { query: &wrong }
        ),
        error(403, "forbidden")
    );
    assert_eq!(
        reply(
            "GET",
            raw,
            "/v1/preferences/capabilities?ignored=2",
            VerifiedOwnerTarget::CapabilityPreferences { query: &bound }
        ),
        error(403, "forbidden")
    );
    assert_eq!(
        reply(
            "POST",
            raw,
            raw,
            VerifiedOwnerTarget::CapabilityPreferences { query: &bound }
        ),
        error(405, "method not allowed")
    );
    assert_eq!(
        reply(
            "GET",
            raw,
            raw,
            VerifiedOwnerTarget::CapabilityPreferences { query: &bound }
        ),
        error(500, "capability preferences unavailable")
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

#[test]
fn unsupported_nontext_preference_does_not_fabricate_enabled_status() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/owner_capability_preferences.sql"
    ))
    .unwrap();
    db.execute(
        "INSERT INTO user_preferences VALUES ('fixture-default','capability:read',x'ff',0)",
        [],
    )
    .unwrap();
    db.execute_batch("PRAGMA query_only=ON").unwrap();
    let store = ReadStore { connection: db };
    let owner = AdmittedOwner::from_admission("fixture-default").unwrap();
    let effects = NoEnrichment;
    let raw = "/v1/preferences/capabilities";
    let fact = VerifiedRawReadFact::from_existing_authority(
        "GET",
        raw,
        VerifiedReadDecision::DirectOwner {
            owner: &owner,
            capabilities: VerifiedCapabilityMask {
                read: false,
                send: false,
                download: false,
            },
            target: VerifiedOwnerTarget::CapabilityPreferences { query: &[] },
        },
    );
    assert_eq!(
        serve_verified_raw_read(
            "GET",
            raw,
            Some(fact),
            Some(OwnerRouteDependencies {
                store: &store,
                list: &effects,
                phone: &effects
            }),
            None,
        ),
        error(500, "capability preferences unavailable")
    );
}

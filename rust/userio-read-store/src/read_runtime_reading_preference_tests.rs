//! Existing legacy owner preference fixtures through the actual opaque
//! runtime handle. No ticket factory or admission changes outside tests.
use super::*;
use crate::{
    verified_read_admission::{
        VerifiedCapabilityMask, VerifiedOuterRefusal, VerifiedOwnerTarget, VerifiedReadDecision,
    },
    AdmittedOwner,
};

#[test]
fn existing_reading_preference_ticket_reaches_same_store() {
    let dir = Fixture::new();
    let fixture_sql = include_str!("../tests/fixtures/owner_reading_preference.sql");
    let db = dir.schema_database(
        "opaque-reading.sqlite",
        &format!("DROP TABLE user_preferences; {fixture_sql}"),
    );
    let before = fs::read(&db).unwrap();
    let config = selected(db.to_str().unwrap(), None);
    let runtime = compose_read_runtime(&config, Some(proof(&config, &db, None, None))).unwrap();
    let reference: serde_json::Value = serde_json::from_str(include_str!(
        "../tests/fixtures/owner_reading_preference.json"
    ))
    .unwrap();
    for case in reference.as_array().unwrap() {
        let query = case["query"].as_str().unwrap();
        let raw = if query.is_empty() {
            "/v1/preferences/reading".to_owned()
        } else {
            format!("/v1/preferences/reading?{query}")
        };
        let pairs = case["pairs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|pair| (pair[0].as_str().unwrap(), pair[1].as_str().unwrap()))
            .collect::<Vec<_>>();
        let owner = AdmittedOwner::from_admission(case["owner"].as_str().unwrap()).unwrap();
        let fact = VerifiedRawReadFact::from_existing_authority(
            "GET",
            &raw,
            VerifiedReadDecision::DirectOwner {
                owner: &owner,
                capabilities: VerifiedCapabilityMask {
                    read: case["read"].as_bool().unwrap(),
                    send: false,
                    download: false,
                },
                target: VerifiedOwnerTarget::ReadingPreference { query: &pairs },
            },
        );
        assert_eq!(
            runtime.serve_verified(Some(runtime.bind_verified_request(fact))),
            NativeReadReply {
                status: 200,
                body: json!({"auto_read":case["auto_read"]}),
            }
        );
    }

    let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
    let raw = "/v1/preferences/reading?user_id=fixture-b";
    for target in [
        VerifiedOwnerTarget::ReadingPreference { query: &[] },
        VerifiedOwnerTarget::Runtime,
    ] {
        let mismatched = VerifiedRawReadFact::from_existing_authority(
            "GET",
            raw,
            VerifiedReadDecision::DirectOwner {
                owner: &owner,
                capabilities: VerifiedCapabilityMask {
                    read: true,
                    send: false,
                    download: false,
                },
                target,
            },
        );
        assert_eq!(
            runtime.serve_verified(Some(runtime.bind_verified_request(mismatched))),
            NativeReadReply {
                status: 403,
                body: json!({"error":"forbidden"})
            }
        );
    }
    let refused = VerifiedRawReadFact::from_existing_authority(
        "GET",
        raw,
        VerifiedReadDecision::Refused(VerifiedOuterRefusal::Unauthorized),
    );
    assert_eq!(
        runtime.serve_verified(Some(runtime.bind_verified_request(refused))),
        NativeReadReply {
            status: 401,
            body: json!({"error":"unauthorized"})
        }
    );
    assert_eq!(runtime.serve_verified(None).status, 503);
    assert_eq!(runtime.dependency_state(), ReadDependencyState::Unverified);
    assert!(runtime
        .service()
        .store()
        .connection
        .is_readonly("main")
        .unwrap());
    drop(runtime);
    assert_eq!(fs::read(&db).unwrap(), before);
}

#[derive(Clone, Copy)]
enum MetadataPreference {
    Ai,
    Send,
    Capabilities,
}

impl MetadataPreference {
    fn path(self) -> &'static str {
        match self {
            Self::Ai => "/v1/preferences/ai",
            Self::Send => "/v1/preferences/send",
            Self::Capabilities => "/v1/preferences/capabilities",
        }
    }

    fn target<'r>(self, query: &'r [(&'r str, &'r str)]) -> VerifiedOwnerTarget<'r> {
        match self {
            Self::Ai => VerifiedOwnerTarget::AiPreference { query },
            Self::Send => VerifiedOwnerTarget::SendPreference { query },
            Self::Capabilities => VerifiedOwnerTarget::CapabilityPreferences { query },
        }
    }

    fn fixture(self) -> (&'static str, &'static str) {
        match self {
            Self::Ai => (
                include_str!("../tests/fixtures/owner_ai_preference.sql"),
                include_str!("../tests/fixtures/owner_ai_preference.json"),
            ),
            Self::Send => (
                include_str!("../tests/fixtures/owner_send_preference.sql"),
                include_str!("../tests/fixtures/owner_send_preference.json"),
            ),
            Self::Capabilities => (
                include_str!("../tests/fixtures/owner_capability_preferences.sql"),
                include_str!("../tests/fixtures/owner_capability_preferences.json"),
            ),
        }
    }

    fn mask(self, case: &serde_json::Value) -> VerifiedCapabilityMask {
        let flags = match self {
            Self::Capabilities => &case["mask"],
            _ => case,
        };
        VerifiedCapabilityMask {
            read: flags["read"].as_bool().unwrap(),
            send: flags["send"].as_bool().unwrap_or(false),
            download: flags["download"].as_bool().unwrap_or(false),
        }
    }

    fn expected(self, case: &serde_json::Value) -> serde_json::Value {
        match self {
            Self::Ai => json!({"paused":case["paused"]}),
            Self::Send => json!({"send_enabled":case["send_enabled"]}),
            Self::Capabilities => json!({"capabilities":case["capabilities"]}),
        }
    }
}

#[test]
fn existing_owner_metadata_preferences_reach_the_same_verified_native_store() {
    for preference in [
        MetadataPreference::Ai,
        MetadataPreference::Send,
        MetadataPreference::Capabilities,
    ] {
        let dir = Fixture::new();
        let (fixture_sql, reference) = preference.fixture();
        let db = dir.schema_database(
            "opaque-metadata.sqlite",
            &format!("DROP TABLE user_preferences; {fixture_sql}"),
        );
        let before = fs::read(&db).unwrap();
        let config = selected(db.to_str().unwrap(), None);
        let runtime = compose_read_runtime(&config, Some(proof(&config, &db, None, None))).unwrap();
        let reference: serde_json::Value = serde_json::from_str(reference).unwrap();

        // Existing legacy reference captures exact display values independently
        // of capability masks and query-supplied user IDs. The runtime consumes
        // the existing opaque verified ticket without changing either fact.
        for case in reference.as_array().unwrap() {
            let query = case["query"].as_str().unwrap();
            let raw = if query.is_empty() {
                preference.path().to_owned()
            } else {
                format!("{}?{query}", preference.path())
            };
            let pairs = case["pairs"]
                .as_array()
                .unwrap()
                .iter()
                .map(|pair| (pair[0].as_str().unwrap(), pair[1].as_str().unwrap()))
                .collect::<Vec<_>>();
            let owner = AdmittedOwner::from_admission(case["owner"].as_str().unwrap()).unwrap();
            let fact = VerifiedRawReadFact::from_existing_authority(
                "GET",
                &raw,
                VerifiedReadDecision::DirectOwner {
                    owner: &owner,
                    capabilities: preference.mask(case),
                    target: preference.target(&pairs),
                },
            );
            assert_eq!(
                runtime.serve_verified(Some(runtime.bind_verified_request(fact))),
                NativeReadReply {
                    status: 200,
                    body: preference.expected(case),
                },
                "{} / {}",
                preference.path(),
                case["owner"]
            );
        }

        let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
        let raw = format!("{}?user_id=fixture-b", preference.path());
        for target in [preference.target(&[]), VerifiedOwnerTarget::Runtime] {
            let mismatched = VerifiedRawReadFact::from_existing_authority(
                "GET",
                &raw,
                VerifiedReadDecision::DirectOwner {
                    owner: &owner,
                    capabilities: VerifiedCapabilityMask {
                        read: true,
                        send: false,
                        download: false,
                    },
                    target,
                },
            );
            assert_eq!(
                runtime.serve_verified(Some(runtime.bind_verified_request(mismatched))),
                NativeReadReply {
                    status: 403,
                    body: json!({"error":"forbidden"})
                }
            );
        }
        for (refusal, status, code) in [
            (VerifiedOuterRefusal::Unauthorized, 401, "unauthorized"),
            (
                VerifiedOuterRefusal::MessengerScope,
                403,
                "messenger_scope_only",
            ),
            (VerifiedOuterRefusal::ReadOnlyToken, 403, "read_only_token"),
        ] {
            let refused = VerifiedRawReadFact::from_existing_authority(
                "GET",
                &raw,
                VerifiedReadDecision::Refused(refusal),
            );
            assert_eq!(
                runtime.serve_verified(Some(runtime.bind_verified_request(refused))),
                NativeReadReply {
                    status,
                    body: json!({"error":code})
                }
            );
        }
        assert_eq!(runtime.serve_verified(None).status, 503);
        assert_eq!(runtime.dependency_state(), ReadDependencyState::Unverified);
        assert!(runtime
            .service()
            .store()
            .connection
            .is_readonly("main")
            .unwrap());
        drop(runtime);
        assert_eq!(fs::read(&db).unwrap(), before);
    }
}

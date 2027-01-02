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

#[test]
fn existing_workspace_event_ticket_reaches_same_readonly_native_store() {
    let dir = Fixture::new();
    let db = dir.database("opaque-workspace-events.sqlite");
    let writer = rusqlite::Connection::open(&db).unwrap();
    writer
        .execute_batch(include_str!("../tests/fixtures/workspace_events_read.sql"))
        .unwrap();
    drop(writer);
    let before = fs::read(&db).unwrap();
    let config = selected(db.to_str().unwrap(), None);
    let runtime = compose_read_runtime(&config, Some(proof(&config, &db, None, None))).unwrap();
    let enabled = VerifiedCapabilityMask {
        read: true,
        send: false,
        download: false,
    };

    for (owner, after, limit, ids, head, cursor) in [
        ("owner-a", 0, 2, vec![1, 3], 9, 3),
        ("owner-a", 3, 100, vec![4], 9, 4),
        ("owner-a", 4, 100, vec![], 9, 4),
        ("owner-a", 99, 1, vec![], 9, 99),
        ("owner-b", 0, 100, vec![2], 10, 2),
        ("missing", 0, 100, vec![], 0, 0),
    ] {
        let owner = AdmittedOwner::from_admission(owner).unwrap();
        let after_text = after.to_string();
        let limit_text = limit.to_string();
        let pairs = [
            ("after", after_text.as_str()),
            ("limit", limit_text.as_str()),
        ];
        let raw = format!("/v1/workspace/events?after={after}&limit={limit}");
        let fact = VerifiedRawReadFact::from_existing_authority(
            "GET",
            &raw,
            VerifiedReadDecision::DirectOwner {
                owner: &owner,
                capabilities: enabled,
                target: VerifiedOwnerTarget::WorkspaceEvents {
                    raw_target: &raw,
                    query: &pairs,
                },
            },
        );
        let reply = runtime.serve_verified(Some(runtime.bind_verified_request(fact)));
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body["schema"], "universal.workspace-events.v1");
        assert_eq!(reply.body["head"], head);
        assert_eq!(reply.body["cursor"], cursor);
        let got_ids: Vec<_> = reply.body["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|event| event["seq"].as_i64().unwrap())
            .collect();
        assert_eq!(got_ids, ids);
        if after == 0 && head == 9 {
            assert_eq!(
                reply.body["events"][0],
                json!({
                    "seq":1,"source":"fixture","message_id":"m1","conversation_id":"direct",
                    "sender":"fictional sender","body":"fictional body","received_at":1.25,
                    "direction":"incoming","sender_is_bot":1,
                    "route_id":"route","account_ref":"account","peer_id":"peer",
                    "conversation_kind":"direct"
                })
            );
        }
    }

    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let raw = "/v1/workspace/events?limit=1";
    let pairs = [("limit", "1")];
    let wrong_pairs = [("limit", "2")];
    for (target, capabilities, code) in [
        (
            VerifiedOwnerTarget::WorkspaceEvents {
                raw_target: raw,
                query: &pairs,
            },
            VerifiedCapabilityMask {
                read: false,
                ..enabled
            },
            "read_capability_disabled",
        ),
        (
            VerifiedOwnerTarget::WorkspaceEvents {
                raw_target: "/v1/workspace/events?limit=2",
                query: &pairs,
            },
            enabled,
            "forbidden",
        ),
        (
            VerifiedOwnerTarget::WorkspaceEvents {
                raw_target: raw,
                query: &wrong_pairs,
            },
            enabled,
            "forbidden",
        ),
        (VerifiedOwnerTarget::Runtime, enabled, "forbidden"),
    ] {
        let fact = VerifiedRawReadFact::from_existing_authority(
            "GET",
            raw,
            VerifiedReadDecision::DirectOwner {
                owner: &owner,
                capabilities,
                target,
            },
        );
        assert_eq!(
            runtime.serve_verified(Some(runtime.bind_verified_request(fact))),
            NativeReadReply {
                status: 403,
                body: json!({"error":code})
            }
        );
    }
    let invalid = "/v1/workspace/events?after=-1";
    let invalid_pairs = [("after", "-1")];
    let bad_cursor = VerifiedRawReadFact::from_existing_authority(
        "GET",
        invalid,
        VerifiedReadDecision::DirectOwner {
            owner: &owner,
            capabilities: enabled,
            target: VerifiedOwnerTarget::WorkspaceEvents {
                raw_target: invalid,
                query: &invalid_pairs,
            },
        },
    );
    assert_eq!(
        runtime.serve_verified(Some(runtime.bind_verified_request(bad_cursor))),
        NativeReadReply {
            status: 400,
            body: json!({"error":"invalid workspace event cursor or limit"})
        }
    );
    let unverified = VerifiedRawReadFact::from_existing_authority(
        "GET",
        raw,
        VerifiedReadDecision::Refused(VerifiedOuterRefusal::Unauthorized),
    );
    assert_eq!(
        runtime.serve_verified(Some(runtime.bind_verified_request(unverified))),
        NativeReadReply {
            status: 401,
            body: json!({"error":"unauthorized"})
        }
    );
    assert_eq!(runtime.serve_verified(None).status, 503);

    // A ticket for this exact already-opened handle cannot be replayed into
    // even a second legitimate handle to the same disposable fixture file.
    let other = compose_read_runtime(&config, Some(proof(&config, &db, None, None))).unwrap();
    let fact = VerifiedRawReadFact::from_existing_authority(
        "GET",
        raw,
        VerifiedReadDecision::DirectOwner {
            owner: &owner,
            capabilities: enabled,
            target: VerifiedOwnerTarget::WorkspaceEvents {
                raw_target: raw,
                query: &pairs,
            },
        },
    );
    assert_eq!(
        other.serve_verified(Some(runtime.bind_verified_request(fact))),
        NativeReadReply {
            status: 403,
            body: json!({"error":"forbidden"})
        }
    );
    assert_eq!(runtime.dependency_state(), ReadDependencyState::Unverified);
    assert!(runtime
        .service()
        .store()
        .connection
        .is_readonly("main")
        .unwrap());
    assert_eq!(
        runtime
            .service()
            .store()
            .connection
            .query_row(
                "SELECT COUNT(*) FROM messages WHERE seen_at IS NOT NULL",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
        0
    );
    drop(other);
    drop(runtime);
    assert_eq!(fs::read(&db).unwrap(), before);
}

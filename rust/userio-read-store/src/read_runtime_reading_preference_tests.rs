//! Existing legacy reading preference fixture through the actual opaque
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

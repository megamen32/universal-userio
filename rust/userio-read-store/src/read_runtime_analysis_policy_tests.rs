//! Existing analysis-policy oracle through the actual opaque same-runtime
//! read handle. All selected rows are owned disposable synthetic fixtures.
use super::*;
use crate::{
    verified_read_admission::{
        VerifiedCapabilityMask, VerifiedOuterRefusal, VerifiedOwnerTarget, VerifiedReadDecision,
    },
    AdmittedOwner,
};

fn mask(read: bool) -> VerifiedCapabilityMask {
    VerifiedCapabilityMask {
        read,
        send: false,
        download: false,
    }
}

#[test]
fn existing_analysis_policy_ticket_gets_same_opened_store_and_exact_gate() {
    let dir = Fixture::new();
    let db = dir.database("opaque-analysis.sqlite");
    let setup = Connection::open(&db).unwrap();
    setup
        .execute_batch(include_str!("../tests/fixtures/workspace_chat_policy.sql"))
        .unwrap();
    setup
        .execute_batch(include_str!(
            "../tests/fixtures/owner_analysis_policy_rows.sql"
        ))
        .unwrap();
    drop(setup);

    let before = fs::read(&db).unwrap();
    let config = selected(db.to_str().unwrap(), None);
    let runtime = compose_read_runtime(&config, Some(proof(&config, &db, None, None))).unwrap();
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let cases: serde_json::Value = serde_json::from_str(include_str!(
        "../tests/fixtures/owner_analysis_policy_route.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let pairs = case["pairs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|pair| (pair[0].as_str().unwrap(), pair[1].as_str().unwrap()))
            .collect::<Vec<_>>();
        let fact = VerifiedRawReadFact::from_existing_authority(
            "GET",
            case["raw"].as_str().unwrap(),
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
        assert_eq!(
            runtime.serve_verified(Some(runtime.bind_verified_request(fact))),
            NativeReadReply {
                status: case["python_response"]["status"].as_u64().unwrap() as u16,
                body: case["python_response"]["body"].clone(),
            },
            "{}",
            case["name"]
        );
    }

    let path = "/v1/conversations/fixture-chat/analysis-policy";
    let raw = "/v1/conversations/fixture-chat/analysis-policy?ignored=1";
    let query = [("ignored", "1")];
    let wrong = [("ignored", "2")];
    for target in [
        VerifiedOwnerTarget::Conversations { query: &query },
        VerifiedOwnerTarget::AnalysisPolicy {
            raw_path: "/v1/conversations/other/analysis-policy",
            decoded_conversation: Some("fixture-chat"),
            query: &query,
        },
        VerifiedOwnerTarget::AnalysisPolicy {
            raw_path: path,
            decoded_conversation: Some("other"),
            query: &query,
        },
        VerifiedOwnerTarget::AnalysisPolicy {
            raw_path: path,
            decoded_conversation: Some("fixture-chat"),
            query: &wrong,
        },
    ] {
        let mismatched = VerifiedRawReadFact::from_existing_authority(
            "GET",
            raw,
            VerifiedReadDecision::DirectOwner {
                owner: &owner,
                capabilities: mask(true),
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
    let phone = "/v1/conversations/fixture-chat/phone-history";
    let unrelated = VerifiedRawReadFact::from_existing_authority(
        "GET",
        phone,
        VerifiedReadDecision::DirectOwner {
            owner: &owner,
            capabilities: mask(true),
            target: VerifiedOwnerTarget::PhoneHistory {
                raw_path: phone,
                decoded_conversation: Some("fixture-chat"),
                query: &[],
            },
        },
    );
    assert_eq!(
        runtime.serve_verified(Some(runtime.bind_verified_request(unrelated))),
        NativeReadReply {
            status: 503,
            body: json!({"error":"read service unavailable"})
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

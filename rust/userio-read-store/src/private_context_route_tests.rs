//! Private context route proof with the ordinary opened read dependency.
//! Synthetic temp SQLite only; no runtime listener, provider or authority setup.
use super::*;
use crate::{
    context_model_labels::TrustedPublicModelLabelSnapshot,
    conversations::ConversationListRow,
    owner_read_router::{ListEffectError, ListRowEnrichment},
    phone_history_handler::{PhoneAudioOutput, PhoneHistoryEffectError},
    read_startup_config::ReadStartupConfig,
    read_startup_dependencies::open_read_dependencies,
    verified_read_admission::{VerifiedCapabilityMask, VerifiedOwnerTarget, VerifiedReadDecision},
    AdmittedOwner,
};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

struct NoEnrichment;

impl ConversationListEffects for NoEnrichment {
    fn complete_list(
        &self,
        _: &AdmittedOwner<'_>,
        _: &[ConversationListRow],
    ) -> Result<Vec<ListRowEnrichment>, ListEffectError> {
        panic!("context preferences must not invoke list effects");
    }
}
impl PhoneHistoryEffects for NoEnrichment {
    fn complete_conversation_and_audio(
        &self,
        _: &AdmittedOwner<'_>,
        _: &str,
        _: &[Value],
    ) -> Result<Vec<PhoneAudioOutput>, PhoneHistoryEffectError> {
        panic!("context preferences must not invoke phone effects");
    }
}

struct Fixture(PathBuf);
impl Fixture {
    fn new(with_preferences: bool) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let folder = loop {
            let path = std::env::temp_dir().join(format!(
                "userio-private-context-fixture-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            match fs::create_dir(&path) {
                Ok(()) => break path,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("fixture directory: {error}"),
            }
        };
        let fixture = Self(folder);
        let db = Connection::open(fixture.0.join("fixture.sqlite")).unwrap();
        if with_preferences {
            db.execute_batch(include_str!(
                "../tests/fixtures/owner_context_preference.sql"
            ))
            .unwrap();
        } else {
            db.execute_batch("CREATE TABLE unrelated (id INTEGER)")
                .unwrap();
        }
        fixture
    }

    fn open(&self, labels: TrustedPublicModelLabelSnapshot<'_>) -> PrivateReadService {
        let path = self.0.join("fixture.sqlite");
        let config = ReadStartupConfig::parse_with_model_labels(
            Some(path.to_str().unwrap()),
            Some(""),
            labels,
        )
        .unwrap();
        PrivateReadService::from_opened(open_read_dependencies(&config).unwrap())
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fact<'a, 'r>(
    owner: &'a AdmittedOwner<'a>,
    raw: &'r str,
    target: VerifiedOwnerTarget<'r>,
) -> VerifiedRawReadFact<'a, 'r> {
    VerifiedRawReadFact::from_existing_authority(
        "GET",
        raw,
        VerifiedReadDecision::DirectOwner {
            owner,
            capabilities: VerifiedCapabilityMask {
                read: false,
                send: false,
                download: false,
            },
            target,
        },
    )
}

fn error(status: u16, text: &str) -> OwnerGetReply {
    OwnerGetReply::Handled {
        status,
        body: json!({"error":text}),
    }
}

#[test]
fn existing_context_route_supported_cases_use_opened_store_and_explicit_labels() {
    let fixture = Fixture::new(true);
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/owner_context_preference.json"
    ))
    .unwrap();
    // Query metadata cannot select owner or override the startup's model labels.
    let raw = "/v1/preferences/context?user_id=foreign&text_model=request";
    let query = [("user_id", "foreign"), ("text_model", "request")];
    for case in cases.as_array().unwrap() {
        let service = fixture.open(TrustedPublicModelLabelSnapshot::Known {
            text: case["text_model"].as_str(),
            image: case["image_model"].as_str(),
        });
        let owner = AdmittedOwner::from_admission(case["owner"].as_str().unwrap()).unwrap();
        let reply = service.serve::<NoEnrichment, NoEnrichment>(
            "GET",
            raw,
            Some(fact(
                &owner,
                raw,
                VerifiedOwnerTarget::ContextPreference { query: &query },
            )),
            None,
        );
        let expected = if case["native_refused"] == true {
            error(500, "context preferences unavailable")
        } else {
            OwnerGetReply::Handled {
                status: 200,
                body: case["python_body"].clone(),
            }
        };
        assert_eq!(reply, expected, "{}", case["owner"]);
    }
}

#[test]
fn missing_labels_never_default_and_scope_refusal_precedes_dependency_check() {
    let fixture = Fixture::new(true);
    let service = fixture.open(TrustedPublicModelLabelSnapshot::Unavailable);
    let owner = AdmittedOwner::from_admission("fixture-absent").unwrap();
    let raw = "/v1/preferences/context?ignored=1";
    let bound = [("ignored", "1")];
    let wrong = [("ignored", "2")];
    let call = |method, request, fact_raw, target| {
        service.serve::<NoEnrichment, NoEnrichment>(
            method,
            request,
            Some(fact(&owner, fact_raw, target)),
            None,
        )
    };
    assert_eq!(
        call(
            "GET",
            raw,
            raw,
            VerifiedOwnerTarget::CapabilityPreferences { query: &bound }
        ),
        error(403, "forbidden")
    );
    assert_eq!(
        call(
            "GET",
            raw,
            raw,
            VerifiedOwnerTarget::ContextPreference { query: &wrong }
        ),
        error(403, "forbidden")
    );
    assert_eq!(
        call(
            "GET",
            raw,
            "/v1/preferences/context?ignored=2",
            VerifiedOwnerTarget::ContextPreference { query: &bound }
        ),
        error(403, "forbidden")
    );
    assert_eq!(
        call(
            "POST",
            raw,
            raw,
            VerifiedOwnerTarget::ContextPreference { query: &bound }
        ),
        error(405, "method not allowed")
    );
    assert_eq!(
        service.serve::<NoEnrichment, NoEnrichment>("GET", raw, None, None),
        error(503, "read service unavailable")
    );
    assert_eq!(
        call(
            "GET",
            raw,
            raw,
            VerifiedOwnerTarget::ContextPreference { query: &bound }
        ),
        error(503, "context model labels unavailable")
    );
}

#[test]
fn missing_storage_and_foreign_effects_cannot_substitute_context_store() {
    let missing = Fixture::new(false);
    let missing_service = missing.open(TrustedPublicModelLabelSnapshot::Known {
        text: None,
        image: None,
    });
    let valid = Fixture::new(true);
    let valid_service = valid.open(TrustedPublicModelLabelSnapshot::Known {
        text: None,
        image: None,
    });
    let owner = AdmittedOwner::from_admission("fixture-absent").unwrap();
    let raw = "/v1/preferences/context";
    let effects = NoEnrichment;
    let foreign = BoundReadEffects::for_existing_store(valid_service.store(), &effects, &effects);
    // Even valid unrelated effects cannot substitute a different store.
    assert_eq!(
        missing_service.serve(
            "GET",
            raw,
            Some(fact(
                &owner,
                raw,
                VerifiedOwnerTarget::ContextPreference { query: &[] }
            )),
            Some(foreign),
        ),
        error(500, "context preferences unavailable")
    );
    let reply = valid_service.serve::<NoEnrichment, NoEnrichment>(
        "GET",
        raw,
        Some(fact(
            &owner,
            raw,
            VerifiedOwnerTarget::ContextPreference { query: &[] },
        )),
        None,
    );
    let OwnerGetReply::Handled { status: 200, body } = reply else {
        panic!("missing context")
    };
    assert_eq!(
        body["context"]["models"],
        json!({
            "text":"MiniMax-M2.7","image":"MiniMax-M3.1-Flash"
        })
    );
}

#[test]
fn unrelated_preference_read_does_not_require_context_labels() {
    let fixture = Fixture::new(true);
    let service = fixture.open(TrustedPublicModelLabelSnapshot::Unavailable);
    let owner = AdmittedOwner::from_admission("fixture-absent").unwrap();
    let raw = "/v1/preferences/reading";
    let effects = NoEnrichment;
    let bound = BoundReadEffects::for_existing_store(service.store(), &effects, &effects);
    assert_eq!(
        service.serve(
            "GET",
            raw,
            Some(fact(
                &owner,
                raw,
                VerifiedOwnerTarget::ReadingPreference { query: &[] }
            )),
            Some(bound),
        ),
        OwnerGetReply::Handled {
            status: 200,
            body: json!({"auto_read":true})
        }
    );
}

#[test]
fn existing_context_wire_preserves_order_from_same_opened_owner_snapshot() {
    use crate::verified_raw_read::private_read_response_parts::{
        serve_verified_read_response_parts_with_context, ReadResponseProjection, ResponseParts,
    };
    use crate::verified_read_admission::outer_refusal_envelope::OrdinaryGetObservations;
    let fixture = Fixture::new(true);
    let cases: Value =
        serde_json::from_str(include_str!("../tests/fixtures/owner_context_wire.json")).unwrap();
    let raw = "/v1/preferences/context?user_id=foreign&text_model=request";
    let query = [("user_id", "foreign"), ("text_model", "request")];
    for case in cases.as_array().unwrap() {
        let service = fixture.open(TrustedPublicModelLabelSnapshot::Known {
            text: case["text_model"].as_str(),
            image: case["image_model"].as_str(),
        });
        let owner = AdmittedOwner::from_admission(case["owner"].as_str().unwrap()).unwrap();
        let reply = serve_verified_read_response_parts_with_context::<NoEnrichment, NoEnrichment>(
            "GET",
            raw,
            Some(fact(
                &owner,
                raw,
                VerifiedOwnerTarget::ContextPreference { query: &query },
            )),
            &OrdinaryGetObservations::fictional_complete(raw),
            None,
            None,
            Some(&service.opened),
        );
        let expected = case["body"]
            .as_str()
            .map(|body| {
                ReadResponseProjection::Response(ResponseParts {
                    status: 200,
                    headers: vec![
                        ("Content-Type", "application/json; charset=utf-8".into()),
                        ("Content-Length", body.len().to_string()),
                    ],
                    body: body.as_bytes().to_vec(),
                })
            })
            .unwrap_or(ReadResponseProjection::Unavailable);
        assert_eq!(reply, expected, "{}", case["owner"]);
        let wrong = serve_verified_read_response_parts_with_context::<NoEnrichment, NoEnrichment>(
            "GET",
            raw,
            Some(fact(
                &owner,
                raw,
                VerifiedOwnerTarget::SendPreference { query: &query },
            )),
            &OrdinaryGetObservations::fictional_complete(raw),
            None,
            None,
            Some(&service.opened),
        );
        assert_eq!(wrong, ReadResponseProjection::Unavailable);
    }
}

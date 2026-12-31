//! Private assembly of already-opened read dependencies with existing verified
//! raw request composition. No listener, credential validation, new principal
//! or readiness transition. Caller must supply the actual existing authority
//! fact and all mandatory effects for this exact opened store.

use crate::{
    context_model_labels::{ModelLabelSnapshotUnavailable, PublicContextModelLabels},
    owner_read_router::{ConversationListEffects, OwnerGetReply},
    phone_history_handler::PhoneHistoryEffects,
    private_read_http::OwnerRouteDependencies,
    read_startup_config::ReadDependencyState,
    read_startup_dependencies::OpenedReadDependencies,
    verified_raw_read::{serve_verified_raw_read_with_context, VerifiedRawReadFact},
    ReadStore,
};

/// An explicit effect bundle for an existing opened store, not an authority.
/// A trusted integration constructs its real list/phone effects from this
/// same store. No no-op or default success path is supplied here.
pub(crate) struct BoundReadEffects<'s, L, P> {
    store: &'s ReadStore,
    list: &'s L,
    phone: &'s P,
}

impl<'s, L, P> BoundReadEffects<'s, L, P>
where
    L: ConversationListEffects,
    P: PhoneHistoryEffects,
{
    pub(crate) fn for_existing_store(store: &'s ReadStore, list: &'s L, phone: &'s P) -> Self {
        Self { store, list, phone }
    }
}

/// Own the one opened read store and release identity throughout private
/// requests. No path, configuration or environment is re-read per route.
/// Opening dependencies alone is not proof of complete service readiness.
pub(crate) struct PrivateReadService {
    opened: OpenedReadDependencies,
}

impl PrivateReadService {
    pub(crate) fn from_opened(opened: OpenedReadDependencies) -> Self {
        Self { opened }
    }

    /// The actual runtime must construct mandatory effects from this same
    /// existing instance. This is not a writable connection or a default grant.
    pub(crate) fn store(&self) -> &ReadStore {
        self.opened.store()
    }

    /// Optional public context metadata from the same immutable startup
    /// configuration. No missing-snapshot default and no request parsing.
    pub(crate) fn context_model_labels(
        &self,
    ) -> Result<&PublicContextModelLabels, ModelLabelSnapshotUnavailable> {
        self.opened.context_model_labels()
    }

    pub(crate) fn dependency_state(&self) -> ReadDependencyState {
        self.opened.dependency_state()
    }

    /// One exact typed context response on this retained opened store.
    /// The verified raw adapter still consumes and checks its immutable fact.
    pub(crate) fn serve_context_wire<'a, 'r>(
        &self, method: &str, raw_target: &str, fact: VerifiedRawReadFact<'a, 'r>,
    ) -> Result<Vec<u8>, OwnerGetReply> {
        crate::verified_raw_read::serve_verified_context_wire(method, raw_target, fact, Some(&self.opened))
    }

    pub(crate) fn serve<'a, 'r, L, P>(
        &self,
        method: &str,
        raw_target: &str,
        fact: Option<VerifiedRawReadFact<'a, 'r>>,
        effects: Option<BoundReadEffects<'_, L, P>>,
    ) -> OwnerGetReply
    where
        L: ConversationListEffects,
        P: PhoneHistoryEffects,
    {
        let store = self.opened.store();
        // Never substitute another connection, even one pointing to the same
        // file. Unavailable/mismatched effects remain absent dependencies.
        // Leave the actual refusal order to the existing raw composer:
        // a rejected authority must not become a dependency error. Runtime
        // metadata has no list/phone dependencies in the existing adapter.
        let owner_dependencies = effects.and_then(|effects| {
            std::ptr::eq(store, effects.store).then_some(OwnerRouteDependencies {
                store,
                list: effects.list,
                phone: effects.phone,
            })
        });
        serve_verified_raw_read_with_context(
            method,
            raw_target,
            fact,
            owner_dependencies,
            Some(self.opened.runtime_identity()),
            Some(&self.opened),
        )
    }
}

#[cfg(test)]
#[path = "private_context_route_tests.rs"]
mod context_route_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        conversations::ConversationListRow,
        owner_read_router::{ListEffectError, ListRowEnrichment},
        phone_history_handler::{PhoneAudioOutput, PhoneHistoryEffectError},
        read_startup_config::ReadStartupConfig,
        read_startup_dependencies::open_read_dependencies,
        verified_read_admission::{
            VerifiedCapabilityMask, VerifiedOuterRefusal, VerifiedOwnerTarget, VerifiedReadDecision,
        },
        AdmittedOwner,
    };
    use rusqlite::Connection;
    use serde_json::{json, Value};
    use std::{
        cell::Cell,
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            loop {
                let path = std::env::temp_dir().join(format!(
                    "userio-private-read-service-fixture-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                match fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => panic!("fixture directory: {e}"),
                }
            }
        }
        fn opened(&self) -> OpenedReadDependencies {
            let path = self.0.join("fixture.sqlite");
            let db = Connection::open(&path).unwrap();
            db.execute_batch(include_str!("../tests/fixtures/private_read_http_list.sql"))
                .unwrap();
            drop(db);
            self.open_again()
        }
        fn open_again(&self) -> OpenedReadDependencies {
            let path = self.0.join("fixture.sqlite");
            // Explicit optional release selection is unavailable; no real file
            // or process configuration is consulted by this fixture.
            let config = ReadStartupConfig::parse(Some(path.to_str().unwrap()), Some("")).unwrap();
            open_read_dependencies(&config).unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct Effects<'a> {
        store: &'a ReadStore,
        calls: Cell<u32>,
        policy: Value,
    }
    impl ConversationListEffects for Effects<'_> {
        fn complete_list(
            &self,
            owner: &AdmittedOwner<'_>,
            rows: &[ConversationListRow],
        ) -> Result<Vec<ListRowEnrichment>, ListEffectError> {
            assert_eq!(owner.user_id(), "fixture-a");
            assert!(self.store.connection.is_readonly("main").unwrap());
            self.calls.set(self.calls.get() + 1);
            Ok(rows
                .iter()
                .map(|row| {
                    assert_eq!(row.id, "same");
                    ListRowEnrichment {
                        conversation_id: row.id.clone(),
                        placeholder_replacement: Some("actual fixture text 😀".into()),
                        analysis_policy: self.policy.clone(),
                    }
                })
                .collect())
        }
    }
    impl PhoneHistoryEffects for Effects<'_> {
        fn complete_conversation_and_audio(
            &self,
            _: &AdmittedOwner<'_>,
            _: &str,
            _: &[Value],
        ) -> Result<Vec<PhoneAudioOutput>, PhoneHistoryEffectError> {
            panic!("list/metadata fixture must not call phone effects")
        }
    }

    fn no_effects<'a>() -> Option<BoundReadEffects<'a, Effects<'a>, Effects<'a>>> {
        None
    }
    fn error(status: u16, message: &str) -> OwnerGetReply {
        OwnerGetReply::Handled {
            status,
            body: json!({"error":message}),
        }
    }

    #[test]
    fn exact_old_list_uses_same_readonly_instance_across_requests_and_metadata() {
        let fixture = Fixture::new();
        let service = PrivateReadService::from_opened(fixture.opened());
        let store = service.store();
        assert_eq!(service.dependency_state(), ReadDependencyState::Unverified);
        assert!(store.connection.is_readonly("main").unwrap());
        let reference: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/private_read_http_list.json"
        ))
        .unwrap();
        let case = &reference["cases"][0];
        let raw = format!(
            "{}?{}",
            reference["route"].as_str().unwrap(),
            case["raw_query"].as_str().unwrap()
        );
        let pairs: Vec<_> = case["decoded_pairs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|pair| (pair[0].as_str().unwrap(), pair[1].as_str().unwrap()))
            .collect();
        let owner = AdmittedOwner::from_admission(case["owner"].as_str().unwrap()).unwrap();
        let capabilities = VerifiedCapabilityMask {
            read: true,
            send: false,
            download: false,
        };
        let direct = || VerifiedReadDecision::DirectOwner {
            owner: &owner,
            capabilities,
            target: VerifiedOwnerTarget::Conversations { query: &pairs },
        };
        let effects = Effects {
            store,
            calls: Cell::new(0),
            policy: case["python_response"]["body"]["conversations"][0]["analysis_policy"].clone(),
        };
        for _ in 0..2 {
            let fact = VerifiedRawReadFact::from_existing_authority("GET", &raw, direct());
            let reply = service.serve(
                "GET",
                &raw,
                Some(fact),
                Some(BoundReadEffects::for_existing_store(
                    store, &effects, &effects,
                )),
            );
            assert_eq!(
                reply,
                OwnerGetReply::Handled {
                    status: 200,
                    body: case["python_response"]["body"].clone()
                }
            );
            assert!(std::ptr::eq(store, service.store()));
            assert_eq!(service.dependency_state(), ReadDependencyState::Unverified);
        }
        assert_eq!(effects.calls.get(), 2);

        let runtime_target = "/v1/runtime?ignored=1";
        let runtime = VerifiedReadDecision::DirectOwner {
            owner: &owner,
            capabilities,
            target: VerifiedOwnerTarget::Runtime,
        };
        let runtime_fact =
            VerifiedRawReadFact::from_existing_authority("GET", runtime_target, runtime);
        assert_eq!(
            service.serve("GET", runtime_target, Some(runtime_fact), no_effects()),
            OwnerGetReply::Handled {
                status: 200,
                body: json!({
                    "schema_version":1,"commit":null,"manifest_sha256":null,"verified":false
                })
            }
        );
        assert_eq!(service.dependency_state(), ReadDependencyState::Unverified);
        assert_eq!(effects.calls.get(), 2);
    }

    #[test]
    fn missing_or_other_store_effects_unavailable_without_masking_refusals() {
        let fixture = Fixture::new();
        let service = PrivateReadService::from_opened(fixture.opened());
        // A second read-only connection to the same fixture is still a
        // different instance, and cannot satisfy this service's bundle.
        let other = fixture.open_again();
        let other_store = other.store();
        assert!(!std::ptr::eq(service.store(), other_store));
        let other_effects = Effects {
            store: other_store,
            calls: Cell::new(0),
            policy: json!({}),
        };
        let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
        let raw = "/v1/conversations";
        let direct = || VerifiedReadDecision::DirectOwner {
            owner: &owner,
            capabilities: VerifiedCapabilityMask {
                read: true,
                send: false,
                download: false,
            },
            target: VerifiedOwnerTarget::Conversations { query: &[] },
        };
        let fact = VerifiedRawReadFact::from_existing_authority("GET", raw, direct());
        assert_eq!(
            service.serve("GET", raw, Some(fact), no_effects()),
            error(503, "read service unavailable")
        );
        let fact = VerifiedRawReadFact::from_existing_authority("GET", raw, direct());
        assert_eq!(
            service.serve(
                "GET",
                raw,
                Some(fact),
                Some(BoundReadEffects::for_existing_store(
                    other_store,
                    &other_effects,
                    &other_effects
                ))
            ),
            error(503, "read service unavailable")
        );
        assert_eq!(
            service.serve("GET", raw, None, no_effects()),
            error(503, "read service unavailable")
        );
        for (decision, expected) in [
            (
                VerifiedReadDecision::UnsupportedLegacy,
                error(403, "forbidden"),
            ),
            (
                VerifiedReadDecision::Refused(VerifiedOuterRefusal::Unauthorized),
                error(401, "unauthorized"),
            ),
        ] {
            let fact = VerifiedRawReadFact::from_existing_authority("GET", raw, decision);
            assert_eq!(
                service.serve(
                    "GET",
                    raw,
                    Some(fact),
                    Some(BoundReadEffects::for_existing_store(
                        other_store,
                        &other_effects,
                        &other_effects
                    ))
                ),
                expected
            );
        }
        assert_eq!(other_effects.calls.get(), 0);
        assert_eq!(service.dependency_state(), ReadDependencyState::Unverified);
    }
}

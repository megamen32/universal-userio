//! Separate dormant semantic/hybrid message syntax boundary. Reuses the
//! existing exact configured-service identity and capability observation;
//! never converts semantic proof into exact text proof or a general grant.
//! No provider, query execution, settings, route activation or readiness.
use super::*;
use crate::search_request_params::{
    first_stripped_search_query, prepare_semantic_embedding_request_shape,
    prepare_semantic_message_parameters, SearchMatchType, SemanticMessageParameters,
};

pub(super) struct BoundConfiguredSemanticMessage<'store, 'request> {
    observed: BoundConfiguredSearch<'store, 'request>,
    parameters: SemanticMessageParameters,
}

impl<'store, 'request> BoundConfiguredSemanticMessage<'store, 'request> {
    /// Only the exact semantic-bound source may provide these existing
    /// configured identity and syntax facts to the private metadata stage.
    /// No raw bound, general admitted owner or permission can escape.
    pub(super) fn rechecked_metadata_inputs<'proof>(
        &'proof self,
        runtime: &PrivateCombinedReadRuntime,
    ) -> Result<
        (
            &'proof VerifiedConfiguredOwner<'store>,
            &'proof SemanticMessageParameters,
        ),
        NativeReadReply,
    > {
        runtime.recheck_private_retained_semantic_message(self)?;
        Ok((configured_only(&self.observed.inner)?, &self.parameters))
    }

    /// Recheck the bound current owner and exact capability mask inside the
    /// very same caller-owned retained read snapshot used for final rows.
    /// The normal full request/config proof still brackets this operation.
    /// No generic owner grant, raw preference selection or nested transaction.
    pub(super) fn rechecked_snapshot_metadata_inputs<'proof>(
        &'proof self,
        runtime: &PrivateCombinedReadRuntime,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> Result<
        (
            &'proof ConfiguredOwnerFacts,
            &'proof SemanticMessageParameters,
        ),
        NativeReadReply,
    > {
        let checked = self.recheck_snapshot_for_coverage(runtime, snapshot)?;
        if !self.parameters.has_query_terms {
            return Err(unavailable());
        }
        Ok(checked)
    }

    // Coverage is also required by the legacy empty-query branch; this
    // helper observes the identical owner and full capability mask without
    // asserting any query terms or enabling a result/provider path.
    fn recheck_snapshot_for_coverage<'proof>(
        &'proof self,
        runtime: &PrivateCombinedReadRuntime,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> Result<
        (
            &'proof ConfiguredOwnerFacts,
            &'proof SemanticMessageParameters,
        ),
        NativeReadReply,
    > {
        let (retained, policy) = runtime.retained_pair();
        if !std::ptr::eq(retained, self.observed.runtime)
            || !std::ptr::eq(policy, self.observed.policy)
            || !self.observed.inbound.proves_no_inbound_match_for(policy)
        {
            return Err(forbidden());
        }
        let store = retained.service().store();
        if !std::ptr::eq(&store.connection, &**snapshot) || snapshot.is_autocommit() {
            return Err(forbidden());
        }
        let outer = configured_only(&self.observed.outer)?;
        let inner = configured_only(&self.observed.inner)?;
        let outer_facts = outer.current_identity(store).map_err(|_| unavailable())?;
        let inner_facts = inner.current_identity(store).map_err(|_| unavailable())?;
        if outer_facts != inner_facts || inner_facts.role() != "owner" {
            return Err(unavailable());
        }
        let values = store
            .configured_capabilities_in_snapshot(inner, snapshot)
            .map_err(|_| unavailable())?;
        let current = SearchCapabilities {
            read: values.read(),
            subscribe: values.subscribe(),
            send: values.send(),
            download: values.download(),
        };
        if current != self.observed.capabilities || !current.read || current.download {
            return Err(unavailable());
        }
        Ok((inner_facts, &self.parameters))
    }

    /// Same already-verified configured owner receipt within the exact
    /// retained snapshot, for fixed configuration/namespace observations.
    /// No new principal or capability constructor.
    pub(super) fn rechecked_snapshot_verified_owner<'proof>(
        &'proof self,
        runtime: &PrivateCombinedReadRuntime,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> Result<
        (
            &'proof VerifiedConfiguredOwner<'store>,
            &'proof SemanticMessageParameters,
        ),
        NativeReadReply,
    > {
        let (_, params) = self.rechecked_snapshot_metadata_inputs(runtime, snapshot)?;
        Ok((configured_only(&self.observed.inner)?, params))
    }

    pub(super) fn rechecked_snapshot_coverage_owner<'proof>(
        &'proof self,
        runtime: &PrivateCombinedReadRuntime,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> Result<
        (
            &'proof VerifiedConfiguredOwner<'store>,
            &'proof SemanticMessageParameters,
        ),
        NativeReadReply,
    > {
        let (_, params) = self.recheck_snapshot_for_coverage(runtime, snapshot)?;
        Ok((configured_only(&self.observed.inner)?, params))
    }

    /// Dormant response-orchestrator preflight, before any provider call.
    /// This supported response slice is exact-match semantic/ hybrid only;
    /// empty terms, all/fuzzy, attachment-capable requests are unavailable.
    /// Never convert them to a guessed successful envelope.
    pub(super) fn require_private_exact_response_mode(
        &self,
        runtime: &PrivateCombinedReadRuntime,
    ) -> Result<(), NativeReadReply> {
        let (_, params) = self.rechecked_metadata_inputs(runtime)?;
        if !params.has_query_terms || params.match_type != SearchMatchType::Exact {
            return Err(refused(503, "search unavailable"));
        }
        Ok(())
    }

    /// Backend-only opaque body shape from the actual same retained semantic
    /// proof. The internal caller derives model from the selected embedding
    /// identity; no request model, general owner or raw query can escape.
    pub(super) fn rechecked_embedding_request_shape(
        &self,
        runtime: &PrivateCombinedReadRuntime,
        selected_model: &str,
    ) -> Result<userio_core::semantic_embedding_request::SemanticEmbeddingQueryShape, NativeReadReply>
    {
        let (verified, _) = self.rechecked_metadata_inputs(runtime)?;
        let (retained, _) = runtime.retained_pair();
        let facts = verified
            .current_identity(retained.service().store())
            .map_err(|_| unavailable())?;
        let owner = AdmittedOwner::from_admission(facts.user_id()).ok_or_else(unavailable)?;
        let pairs = self.observed.parsed.query_pairs();
        prepare_semantic_embedding_request_shape(
            VerifiedSearchQuery {
                owner: &owner,
                read: self.observed.capabilities.read,
                decoded_query: &pairs,
            },
            &pairs,
            selected_model,
        )
        .map_err(request_error)
    }

    // The actual backend effect is a descendant of the same private
    // configured composition. Return the private body type, never raw q.
    pub(super) fn rechecked_backend_embedding_post_body(
        &self,
        runtime: &PrivateCombinedReadRuntime,
        selected_model: &str,
    ) -> Result<BackendEmbeddingPostBody, NativeReadReply> {
        let shape = self.rechecked_embedding_request_shape(runtime, selected_model)?;
        let pairs = self.observed.parsed.query_pairs();
        let text = first_stripped_search_query(&pairs);
        Ok(BackendEmbeddingPostBody {
            shape,
            model: selected_model.to_owned(),
            input: [userio_core::semantic_embedding_request::instruction_query(
                selected_model,
                text,
            )],
        })
    }
}

impl NativeReadRuntimeHandle {
    fn verify_private_configured_semantic_message<'store, 'request>(
        &'store self,
        policy: &'store SelectedAuthStartup,
        method: &str,
        raw_target: &'request str,
        headers: &[(&str, &str)],
        now: f64,
    ) -> Result<BoundConfiguredSemanticMessage<'store, 'request>, NativeReadReply> {
        let observed =
            self.observe_private_configured_search(policy, method, raw_target, headers, now)?;
        let parameters = self.recheck_private_semantic_parameters(&observed)?;
        Ok(BoundConfiguredSemanticMessage {
            observed,
            parameters,
        })
    }

    fn recheck_private_semantic_parameters(
        &self,
        observed: &BoundConfiguredSearch<'_, '_>,
    ) -> Result<SemanticMessageParameters, NativeReadReply> {
        let identity = self.recheck_private_configured_search_identity(observed)?;
        let owner = AdmittedOwner::from_admission(identity.user_id()).ok_or_else(unavailable)?;
        let pairs = observed.parsed.query_pairs();
        let parameters = prepare_semantic_message_parameters(
            VerifiedSearchQuery {
                owner: &owner,
                read: observed.capabilities.read,
                decoded_query: &pairs,
            },
            &pairs,
        )
        .map_err(request_error)?;
        // Preserve the currently implemented download-disabled subset. Never
        // silently claim attachment-capable hybrid/semantic handling.
        if observed.capabilities.download {
            return Err(refused(503, "attachment search unavailable"));
        }
        Ok(parameters)
    }
}

impl PrivateCombinedReadRuntime {
    pub(super) fn verify_private_retained_semantic_message<'store, 'request>(
        &'store self,
        method: &str,
        raw_target: &'request str,
        headers: &[(&str, &str)],
    ) -> Result<BoundConfiguredSemanticMessage<'store, 'request>, NativeReadReply> {
        let elapsed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| unavailable())?;
        let (runtime, policy) = self.retained_pair();
        runtime.verify_private_configured_semantic_message(
            policy,
            method,
            raw_target,
            headers,
            elapsed.as_secs_f64(),
        )
    }

    pub(super) fn recheck_private_retained_semantic_message(
        &self,
        bound: &BoundConfiguredSemanticMessage<'_, '_>,
    ) -> Result<(), NativeReadReply> {
        let (runtime, policy) = self.retained_pair();
        if !std::ptr::eq(policy, bound.observed.policy) {
            return Err(forbidden());
        }
        let parameters = runtime.recheck_private_semantic_parameters(&bound.observed)?;
        if parameters != bound.parameters {
            return Err(unavailable());
        }
        Ok(())
    }
}

#[path = "hybrid_exact_selection.rs"]
mod hybrid_exact_selection;
pub(super) use hybrid_exact_selection::BoundHybridExactSelection;

#[cfg(test)]
mod tests {
    use super::super::super::{
        compose_process_read_runtime,
        tests::{configured_metadata::configured_fixture, Fixture},
    };
    use super::*;
    use crate::{
        auth_startup_config::{fictional_auth_startup, fictional_auth_startup_with_inbound},
        read_process_startup::select_startup,
        search_request_params::{SearchMatchType, SemanticMessageMode},
    };
    use rusqlite::Connection;
    use std::{fs, path::Path};

    const HEADERS: [(&str, &str); 1] = [("authorization", "Bearer fictional-semantic")];
    const ROUTE: &str = "/v1/search?q=fixture&scope=message&mode=semantic";
    fn opened(path: &Path) -> NativeReadRuntimeHandle {
        let selection = select_startup(|name| match name {
            "USERIO_DB_PATH" => Some(path.as_os_str().to_owned()),
            "USERIO_RELEASE_FILE" | "USERIO_AI_MODEL" | "USERIO_AI_IMAGE_MODEL" => None,
            _ => panic!("unexpected fictional selector"),
        })
        .unwrap();
        compose_process_read_runtime(&selection).unwrap()
    }
    fn enabled(path: &Path) {
        let db = Connection::open(path).unwrap();
        db.execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read';
        UPDATE user_preferences SET value='0' WHERE user_id='fictional-configured-owner' AND key='capability:download';").unwrap();
    }
    #[test]
    fn retained_snapshot_refuses_foreign_store_and_changed_read_or_download() {
        use crate::read_process_startup::combined_selection::fictional_pair;
        let fixture = Fixture::new();
        let path = configured_fixture(&fixture, "semantic-snapshot-capability.sqlite");
        enabled(&path);
        let retained = || {
            let read = select_startup(|name| match name {
                "USERIO_DB_PATH" => Some(path.as_os_str().to_owned()),
                "USERIO_RELEASE_FILE" | "USERIO_AI_MODEL" | "USERIO_AI_IMAGE_MODEL" => None,
                _ => panic!("unexpected fictional selector"),
            })
            .unwrap();
            fictional_pair(
                read,
                fictional_auth_startup("fictional-semantic", "").unwrap(),
            )
            .unwrap()
            .open_combined_read_runtime()
            .unwrap()
        };
        let runtime = retained();
        let bound = runtime
            .verify_private_retained_semantic_message("GET", ROUTE, &HEADERS)
            .unwrap();
        let (handle, _) = runtime.retained_pair();
        let snapshot = handle
            .service()
            .store()
            .connection
            .unchecked_transaction()
            .unwrap();
        assert_eq!(
            bound
                .rechecked_snapshot_metadata_inputs(&runtime, &snapshot)
                .unwrap()
                .0
                .user_id(),
            "fictional-configured-owner"
        );
        let foreign = retained();
        let (other, _) = foreign.retained_pair();
        let wrong = other
            .service()
            .store()
            .connection
            .unchecked_transaction()
            .unwrap();
        assert!(bound
            .rechecked_snapshot_metadata_inputs(&runtime, &wrong)
            .is_err());
        wrong.rollback().unwrap();
        snapshot.rollback().unwrap();
        let db = Connection::open(&path).unwrap();
        db.execute("UPDATE user_preferences SET value='0' WHERE user_id='fictional-configured-owner' AND key='capability:read'", []).unwrap();
        let snapshot = handle
            .service()
            .store()
            .connection
            .unchecked_transaction()
            .unwrap();
        assert!(bound
            .rechecked_snapshot_metadata_inputs(&runtime, &snapshot)
            .is_err());
        snapshot.rollback().unwrap();
        db.execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key IN ('capability:read','capability:download');").unwrap();
        let snapshot = handle
            .service()
            .store()
            .connection
            .unchecked_transaction()
            .unwrap();
        assert!(bound
            .rechecked_snapshot_metadata_inputs(&runtime, &snapshot)
            .is_err());
        snapshot.rollback().unwrap();
    }

    #[test]
    fn private_success_response_preflight_refuses_empty_default_all_and_fuzzy() {
        use crate::read_process_startup::combined_selection::fictional_pair;
        let fixture = Fixture::new();
        let path = configured_fixture(&fixture, "semantic-response-preflight.sqlite");
        enabled(&path);
        let read = select_startup(|name| match name {
            "USERIO_DB_PATH" => Some(path.as_os_str().to_owned()),
            "USERIO_RELEASE_FILE" | "USERIO_AI_MODEL" | "USERIO_AI_IMAGE_MODEL" => None,
            _ => panic!("unexpected fictional selector"),
        })
        .unwrap();
        let runtime = fictional_pair(
            read,
            fictional_auth_startup("fictional-semantic", "").unwrap(),
        )
        .unwrap()
        .open_combined_read_runtime()
        .unwrap();
        for (route, supported) in [
            (
                "/v1/search?q=fixture&scope=message&mode=semantic&match_type=exact",
                true,
            ),
            (
                "/v1/search?q=fixture&scope=message&mode=hybrid&match_type=exact",
                true,
            ),
            ("/v1/search?q=fixture&scope=message&mode=semantic", false),
            (
                "/v1/search?q=fixture&scope=message&mode=hybrid&match_type=all",
                false,
            ),
            (
                "/v1/search?q=fixture&scope=message&mode=semantic&match_type=fuzzy",
                false,
            ),
            (
                "/v1/search?q=&scope=message&mode=semantic&match_type=exact",
                false,
            ),
        ] {
            let bound = runtime
                .verify_private_retained_semantic_message("GET", route, &HEADERS)
                .unwrap();
            assert_eq!(
                bound.require_private_exact_response_mode(&runtime).is_ok(),
                supported,
                "{route}"
            );
        }
    }

    #[test]
    fn retained_semantic_and_exact_mode_gates_are_disjoint() {
        let fixture = Fixture::new();
        let path = configured_fixture(&fixture, "semantic-syntax.sqlite");
        enabled(&path);
        let before = fs::read(&path).unwrap();
        let runtime = opened(&path);
        let policy = fictional_auth_startup("fictional-semantic", "").unwrap();
        let route=format!("{ROUTE}&source=TELEGRAM&account_ref=fixture&conversation_ids=a,b,a&limit=500&offset=-1&user_id=fictional-other&mode=text");
        let proof = runtime
            .verify_private_configured_semantic_message(&policy, "GET", &route, &HEADERS, 10.0)
            .unwrap();
        assert_eq!(proof.parameters.mode, SemanticMessageMode::Semantic);
        assert_eq!(proof.parameters.source.as_deref(), Some("telegram"));
        assert_eq!(proof.parameters.account_ref.as_deref(), Some("fixture"));
        assert_eq!(proof.parameters.conversation_ids, ["a", "b", "a"]);
        assert_eq!(proof.parameters.limit, 200);
        assert_eq!(proof.parameters.offset, 0);
        assert_eq!(proof.parameters.match_type, SearchMatchType::All);
        assert_eq!(
            runtime
                .recheck_private_semantic_parameters(&proof.observed)
                .unwrap(),
            proof.parameters
        );
        let error = runtime
            .verify_private_configured_search(&policy, "GET", &route, &HEADERS, 10.0)
            .err()
            .unwrap();
        assert_eq!(error.status, 503);
        let text = "/v1/search?scope=message&mode=text&match_type=exact";
        assert!(runtime
            .verify_private_configured_search(&policy, "GET", text, &HEADERS, 10.0)
            .is_ok());
        assert_eq!(
            runtime
                .verify_private_configured_semantic_message(&policy, "GET", text, &HEADERS, 10.0)
                .err()
                .unwrap()
                .status,
            503
        );
        let hybrid = "/v1/search?scope=message&limit=3&offset=2";
        assert_eq!(
            runtime
                .verify_private_configured_semantic_message(&policy, "GET", hybrid, &HEADERS, 10.0)
                .unwrap()
                .parameters
                .mode,
            SemanticMessageMode::Hybrid
        );
        assert_eq!(fs::read(&path).unwrap(), before);
    }
    #[test]
    fn exact_existing_denial_order_and_scope_fail_closed() {
        let fixture = Fixture::new();
        let path = configured_fixture(&fixture, "semantic-denial.sqlite");
        let runtime = opened(&path);
        let policy = fictional_auth_startup("fictional-semantic", "").unwrap();
        let malformed = "/v1/search?scope=message&mode=semantic&match_type=invalid";
        let denied = runtime
            .verify_private_configured_semantic_message(&policy, "GET", malformed, &HEADERS, 10.0)
            .err()
            .unwrap();
        assert_eq!(denied.body, json!({"error":"read_capability_disabled"}));
        enabled(&path);
        for (target, status) in [
            (malformed, 400),
            ("/v1/search?scope=conversation&mode=semantic", 503),
            ("/v1/search?scope=message&mode=invalid", 400),
            (
                "/v1/search?scope=message&mode=semantic&conversation_ids=bad%20id",
                400,
            ),
            ("/v1/search?scope=message&mode=semantic&offset=wat", 400),
            ("/v1/search/", 403),
        ] {
            assert_eq!(
                runtime
                    .verify_private_configured_semantic_message(
                        &policy, "GET", target, &HEADERS, 10.0
                    )
                    .err()
                    .unwrap()
                    .status,
                status
            );
        }
        let inbound =
            fictional_auth_startup_with_inbound("fictional-semantic", Some("[{}]")).unwrap();
        assert_eq!(
            runtime
                .verify_private_configured_semantic_message(&inbound, "GET", ROUTE, &HEADERS, 10.0)
                .err()
                .unwrap()
                .status,
            503
        );
        assert_eq!(
            runtime
                .verify_private_configured_semantic_message(&policy, "GET", ROUTE, &[], 10.0)
                .err()
                .unwrap()
                .status,
            503
        );
        let proof = runtime
            .verify_private_configured_semantic_message(&policy, "GET", ROUTE, &HEADERS, 10.0)
            .unwrap();
        let other = opened(&path);
        assert_eq!(
            other
                .recheck_private_semantic_parameters(&proof.observed)
                .err()
                .unwrap()
                .status,
            403
        );
        let db = Connection::open(&path).unwrap();
        db.execute("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:download'",[]).unwrap();
        drop(db);
        assert_eq!(
            runtime
                .recheck_private_semantic_parameters(&proof.observed)
                .err()
                .unwrap()
                .status,
            503
        );
        assert_eq!(
            runtime
                .verify_private_configured_semantic_message(&policy, "GET", ROUTE, &HEADERS, 10.0)
                .err()
                .unwrap()
                .body,
            json!({"error":"attachment search unavailable"})
        );
    }
}

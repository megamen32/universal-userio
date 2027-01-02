//! Dormant semantic-specific request metadata, never a provider request or
//! authority. Uses only the actual retained semantic proof and existing
//! namespace/config identity projection, with legacy nonsecret opt-in.
//! No vector, query body, endpoint, credential, transport or response receipt.
use super::super::configured_semantic_admission::BoundConfiguredSemanticMessage;
use super::{
    canonical_dimensions, effective_coverage_field, effective_identity, read_saved_fields,
    select_defaults,
    semantic_namespace_observation::{observe_snapshot, NamespaceObservationError, ObservedOrigin},
    unavailable, ConfiguredCoverageIdentity, NativeReadReply, PrivateCombinedReadRuntime,
    SelectedCoverageDefaults,
};
use crate::{
    search_request_params::{python_strip, SemanticMessageParameters},
    ReadStore,
};
use serde_json::{json, Value};
use std::ffi::OsString;

const ENABLED: &str = "USERIO_SEARCH_SEMANTIC_ENABLED";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SemanticQueryPreparationError {
    EmptyQuery,
    NotConfigured,
    Namespace(NamespaceObservationError),
    Unavailable,
    UnsafeCollection,
    Changed,
}

struct SelectedSemanticQueryDefaults {
    identity: SelectedCoverageDefaults,
    enabled: String,
}

fn select_semantic_defaults(
    mut select: impl FnMut(&str) -> Option<OsString>,
) -> Result<SelectedSemanticQueryDefaults, SemanticQueryPreparationError> {
    let identity =
        select_defaults(&mut select).map_err(|_| SemanticQueryPreparationError::Unavailable)?;
    let enabled = select(ENABLED)
        .map(OsString::into_string)
        .transpose()
        .map_err(|_| SemanticQueryPreparationError::Unavailable)?
        .unwrap_or_default();
    Ok(SelectedSemanticQueryDefaults { identity, enabled })
}

fn truthy(value: &str) -> bool {
    matches!(
        python_strip(value).to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

// The saved row exists even if enabled is NULL (legacy str(None) becomes
// empty). Only an absent row inherits deployment opt-in. No token, key,
// limits, model, vector or body column selected here.
/// Exact-ID legacy availability exposes disabled metadata only when the
/// actual saved opt-in or absent-row process default proves it disabled.
pub(super) fn literal_lookup_semantic_disabled(
    store: &ReadStore,
    owner: &str,
) -> Result<bool, NativeReadReply> {
    let enabled = saved_enabled(store, owner).map_err(|_| unavailable())?;
    let enabled = match enabled {
        Some(value) => value,
        None => std::env::var_os(ENABLED)
            .map(OsString::into_string)
            .transpose()
            .map_err(|_| unavailable())?
            .unwrap_or_default(),
    };
    Ok(!truthy(&enabled))
}

fn saved_enabled(
    store: &ReadStore,
    owner: &str,
) -> Result<Option<String>, SemanticQueryPreparationError> {
    use SemanticQueryPreparationError::Unavailable;
    let mut statement = store.connection.prepare(
        "SELECT CAST(enabled AS TEXT) FROM main.user_search_settings WHERE user_id=?1 COLLATE BINARY LIMIT 2"
    ).map_err(|_| Unavailable)?;
    let mut rows = statement.query([owner]).map_err(|_| Unavailable)?;
    let Some(row) = rows.next().map_err(|_| Unavailable)? else {
        return Ok(None);
    };
    let enabled = row
        .get::<_, Option<String>>(0)
        .map_err(|_| Unavailable)?
        .unwrap_or_default();
    if rows.next().map_err(|_| Unavailable)?.is_some() {
        return Err(Unavailable);
    }
    Ok(Some(enabled))
}

// Metadata only, deliberately no vector/body/endpoint/token. Keep exact
// legacy query filter: owner and optional conversation allow-list. Source
// and account remain bound in SemanticMessageParameters for later live-row
// verification; the Python provider query does not send those filters.
#[derive(Eq, PartialEq)]
struct QdrantQueryMetadata {
    method: &'static str,
    path: String,
    timeout_seconds: u16,
    limit: u16,
    with_payload: bool,
    filter: Value,
}

fn metadata(
    owner: &str,
    identity: &ConfiguredCoverageIdentity,
    parameters: &SemanticMessageParameters,
) -> Result<QdrantQueryMetadata, SemanticQueryPreparationError> {
    // Do not generate ambiguous URL paths from malformed configured names.
    // The supported ordinary collection is one literal safe segment; no
    // URL encoding, traversal, absolute target or alternate namespace.
    if identity.collection.is_empty()
        || matches!(identity.collection.as_str(), "." | "..")
        || !identity
            .collection
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
    {
        return Err(SemanticQueryPreparationError::UnsafeCollection);
    }
    let mut must = vec![json!({"key":"user_id","match":{"value":owner}})];
    if !parameters.conversation_ids.is_empty() {
        must.push(json!({"key":"conversation_id","match":{"any":parameters.conversation_ids}}));
    }
    // Legacy min(200,(offset+limit)*3), then max(1,min(...,200)).
    let limit = parameters
        .offset
        .saturating_add(i64::from(parameters.limit))
        .saturating_mul(3)
        .clamp(1, 200) as u16;
    Ok(QdrantQueryMetadata {
        method: "POST",
        path: format!("/collections/{}/points/search", identity.collection),
        timeout_seconds: 45,
        limit,
        with_payload: true,
        filter: json!({"must":must}),
    })
}

#[derive(Eq, PartialEq)]
struct ObservedRequestMetadata {
    identity: ConfiguredCoverageIdentity,
    origin: ObservedOrigin,
    request: QdrantQueryMetadata,
    // These are already selected identity fields from this very snapshot.
    // Keep private for the actual embedding identity precedence source.
    embedding_model: String,
    embedding_dimensions: String,
    // Selected endpoint values remain private in the same bound metadata.
    qdrant_url: String,
    embedding_url: String,
}

// Fixed same retained SQLite snapshot projection, also used by the private
// backend credential source. Not an arbitrary connection or owner selector.
fn observe_bound_snapshot(
    store: &ReadStore,
    owner: &crate::configured_owner_principal::VerifiedConfiguredOwner<'_>,
    parameters: &SemanticMessageParameters,
    defaults: &SelectedSemanticQueryDefaults,
    snapshot: &rusqlite::Connection,
) -> Result<ObservedRequestMetadata, SemanticQueryPreparationError> {
    use SemanticQueryPreparationError::*;
    if !std::ptr::eq(&store.connection, snapshot) {
        return Err(Unavailable);
    }
    if !parameters.has_query_terms {
        return Err(EmptyQuery);
    }
    let facts = owner.current_identity(store).map_err(|_| Unavailable)?;
    let saved = read_saved_fields(store, owner).map_err(|_| Unavailable)?;
    let enabled = saved_enabled(store, facts.user_id())?;
    if !truthy(enabled.as_deref().unwrap_or(&defaults.enabled)) {
        return Err(NotConfigured);
    }
    let identity = effective_identity(&saved, &defaults.identity)
        .map_err(|_| Unavailable)?
        .ok_or(NotConfigured)?;
    let origin = observe_snapshot(snapshot, facts.user_id(), &identity).map_err(Namespace)?;
    let request = metadata(facts.user_id(), &identity, parameters)?;
    Ok(ObservedRequestMetadata {
        identity,
        origin,
        request,
        embedding_model: effective_coverage_field(&saved, &defaults.identity, 3).to_owned(),
        embedding_dimensions: canonical_dimensions(&saved.dimensions, &defaults.identity.values[4]),
        qdrant_url: effective_coverage_field(&saved, &defaults.identity, 0).to_owned(),
        embedding_url: effective_coverage_field(&saved, &defaults.identity, 2).to_owned(),
    })
}

fn observe(
    runtime: &PrivateCombinedReadRuntime,
    bound: &BoundConfiguredSemanticMessage<'_, '_>,
    defaults: &SelectedSemanticQueryDefaults,
) -> Result<ObservedRequestMetadata, SemanticQueryPreparationError> {
    use SemanticQueryPreparationError::*;
    let (owner, parameters) = bound
        .rechecked_metadata_inputs(runtime)
        .map_err(|_| Unavailable)?;
    if !parameters.has_query_terms {
        return Err(EmptyQuery);
    }
    let (retained, _) = runtime.retained_pair();
    let store = retained.service().store();
    // Coherent single read-only snapshot for config + opt-in + namespace.
    // No new path, raw caller owner, credentials, actual provider or write.
    let snapshot = store
        .connection
        .unchecked_transaction()
        .map_err(|_| Unavailable)?;
    let result = observe_bound_snapshot(store, owner, parameters, defaults, &snapshot);
    snapshot.rollback().map_err(|_| Unavailable)?;
    runtime
        .recheck_private_retained_semantic_message(bound)
        .map_err(|_| Unavailable)?;
    result
}

/// This receipt is only non-executable request metadata coupled to the
/// actual semantic bound. Never returns an owner, endpoint, token, vector,
/// serialized provider request, response provenance or readiness.
pub(super) struct BoundQdrantQueryMetadata<'borrow, 'store, 'request> {
    runtime: &'borrow PrivateCombinedReadRuntime,
    bound: &'borrow BoundConfiguredSemanticMessage<'store, 'request>,
    observed: ObservedRequestMetadata,
}

impl PrivateCombinedReadRuntime {
    pub(super) fn prepare_private_semantic_query_metadata<'borrow, 'store, 'request>(
        &'borrow self,
        bound: &'borrow BoundConfiguredSemanticMessage<'store, 'request>,
    ) -> Result<BoundQdrantQueryMetadata<'borrow, 'store, 'request>, SemanticQueryPreparationError>
    {
        self.recheck_private_retained_semantic_message(bound)
            .map_err(|_| SemanticQueryPreparationError::Unavailable)?;
        let defaults = select_semantic_defaults(|name| std::env::var_os(name))?;
        self.prepare_with_selected_semantic_defaults(bound, &defaults)
    }
    fn prepare_with_selected_semantic_defaults<'borrow, 'store, 'request>(
        &'borrow self,
        bound: &'borrow BoundConfiguredSemanticMessage<'store, 'request>,
        defaults: &SelectedSemanticQueryDefaults,
    ) -> Result<BoundQdrantQueryMetadata<'borrow, 'store, 'request>, SemanticQueryPreparationError>
    {
        let observed = observe(self, bound, defaults)?;
        Ok(BoundQdrantQueryMetadata {
            runtime: self,
            bound,
            observed,
        })
    }
}

impl BoundQdrantQueryMetadata<'_, '_, '_> {
    /// Observe the same actual current nonsecret config/namespace and exact
    /// configured identity/mask inside the retained final row Transaction.
    /// The full external credential/endpoint proof still brackets it.
    fn recheck_private_query_snapshot(
        &self,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> Result<(), SemanticQueryPreparationError> {
        let defaults = select_semantic_defaults(|name| std::env::var_os(name))?;
        let (runtime, _) = self.runtime.retained_pair();
        let store = runtime.service().store();
        if !std::ptr::eq(&store.connection, &**snapshot) || snapshot.is_autocommit() {
            return Err(SemanticQueryPreparationError::Changed);
        }
        let (verified, parameters) = self
            .bound
            .rechecked_snapshot_verified_owner(self.runtime, snapshot)
            .map_err(|_| SemanticQueryPreparationError::Unavailable)?;
        if observe_bound_snapshot(store, verified, parameters, &defaults, snapshot)?
            != self.observed
        {
            return Err(SemanticQueryPreparationError::Changed);
        }
        Ok(())
    }

    pub(super) fn recheck(&self) -> Result<(), SemanticQueryPreparationError> {
        self.runtime
            .recheck_private_retained_semantic_message(self.bound)
            .map_err(|_| SemanticQueryPreparationError::Unavailable)?;
        let defaults = select_semantic_defaults(|name| std::env::var_os(name))?;
        self.recheck_with_defaults(&defaults)
    }
    fn recheck_with_defaults(
        &self,
        defaults: &SelectedSemanticQueryDefaults,
    ) -> Result<(), SemanticQueryPreparationError> {
        if observe(self.runtime, self.bound, defaults)? != self.observed {
            return Err(SemanticQueryPreparationError::Changed);
        }
        Ok(())
    }
}

#[path = "semantic_embedding_selection.rs"]
mod embedding_selection;
#[path = "semantic_coverage_observation.rs"]
mod semantic_coverage_observation;

#[cfg(test)]
mod tests {
    use super::super::super::super::tests::{configured_metadata::configured_fixture, Fixture};
    use super::*;
    use crate::{
        auth_startup_config::fictional_auth_startup,
        read_process_startup::{combined_selection::fictional_pair, select_startup},
    };
    use rusqlite::Connection;
    use std::{fs, path::Path};

    pub(super) const OWNER: &str = "fictional-configured-owner";
    pub(super) const HEADERS: [(&str, &str); 1] =
        [("authorization", "Bearer fictional-semantic-query")];
    pub(super) const ROUTE:&str="/v1/search?q=fixture&scope=message&mode=semantic&limit=5&offset=2&conversation_ids=a,b,a&source=telegram&account_ref=fixture&user_id=fictional-other";

    pub(super) fn retained(path: &Path) -> PrivateCombinedReadRuntime {
        let read = select_startup(|name| match name {
            "USERIO_DB_PATH" => Some(path.as_os_str().to_owned()),
            "USERIO_RELEASE_FILE" | "USERIO_AI_MODEL" | "USERIO_AI_IMAGE_MODEL" => None,
            _ => panic!("unexpected fictional selector"),
        })
        .unwrap();
        fictional_pair(
            read,
            fictional_auth_startup("fictional-semantic-query", "").unwrap(),
        )
        .unwrap()
        .open_combined_read_runtime()
        .unwrap()
    }
    fn defaults(enabled: &str, collection: &str) -> SelectedSemanticQueryDefaults {
        select_semantic_defaults(|name| match name {
            "USERIO_SEARCH_QDRANT_URL" => Some("fixture-q".into()),
            "USERIO_SEARCH_QDRANT_COLLECTION" => Some(collection.into()),
            "USERIO_SEARCH_EMBEDDING_URL" => Some("fixture-e".into()),
            "USERIO_SEARCH_EMBEDDING_MODEL" => Some("fixture-m".into()),
            ENABLED => Some(enabled.into()),
            _ => None,
        })
        .unwrap()
    }
    pub(super) fn setup(path: &Path) {
        let db = Connection::open(path).unwrap();
        db.execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read';
        UPDATE user_preferences SET value='0' WHERE user_id='fictional-configured-owner' AND key='capability:download';
        CREATE TABLE IF NOT EXISTS user_search_settings(user_id TEXT PRIMARY KEY,enabled INTEGER NOT NULL DEFAULT 0,qdrant_url TEXT NOT NULL DEFAULT '',qdrant_collection TEXT NOT NULL DEFAULT '',embedding_url TEXT NOT NULL DEFAULT '',embedding_model TEXT NOT NULL DEFAULT '',dimensions INTEGER NOT NULL DEFAULT 2048);
        CREATE TABLE IF NOT EXISTS search_vector_namespace_v2(user_id TEXT NOT NULL,fingerprint TEXT NOT NULL,collection TEXT NOT NULL,checkpoint INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(user_id,fingerprint),UNIQUE(user_id,collection));
        CREATE TABLE IF NOT EXISTS search_vector_meta(name TEXT PRIMARY KEY,value TEXT NOT NULL,updated_at REAL NOT NULL);").unwrap();
    }
    pub(super) fn register(path: &Path, owner: &str, selected: &SelectedSemanticQueryDefaults) {
        let identity = effective_identity(&Default::default(), &selected.identity)
            .unwrap()
            .unwrap();
        Connection::open(path).unwrap().execute(
            "INSERT INTO search_vector_namespace_v2(user_id,fingerprint,collection) VALUES (?1,?2,?3)",
            (owner,identity.fingerprint,identity.collection)).unwrap();
    }

    #[test]
    fn exact_retained_namespace_filter_and_limit_no_vector_or_owner_override() {
        let fixture = Fixture::new();
        let path = configured_fixture(&fixture, "semantic-query.sqlite");
        setup(&path);
        let selected = defaults(" YES ", "fictional-collection");
        register(&path, "fictional-other", &selected);
        let runtime = retained(&path);
        let bound = runtime
            .verify_private_retained_semantic_message("GET", ROUTE, &HEADERS)
            .unwrap();
        assert_eq!(
            runtime
                .prepare_with_selected_semantic_defaults(&bound, &selected)
                .err(),
            Some(SemanticQueryPreparationError::Namespace(
                NamespaceObservationError::Unverified
            ))
        );
        register(&path, OWNER, &selected);
        let before = fs::read(&path).unwrap();
        let observed = runtime
            .prepare_with_selected_semantic_defaults(&bound, &selected)
            .unwrap();
        let request = &observed.observed.request;
        assert_eq!(request.method, "POST");
        assert_eq!(
            request.path,
            "/collections/fictional-collection/points/search"
        );
        assert_eq!(request.timeout_seconds, 45);
        assert!(request.with_payload);
        assert_eq!(request.limit, 21);
        assert_eq!(
            request.filter,
            json!({"must":[{"key":"user_id","match":{"value":OWNER}},{"key":"conversation_id","match":{"any":["a","b","a"]}}]})
        );
        observed.recheck_with_defaults(&selected).unwrap();
        let other = retained(&path);
        assert_eq!(
            other
                .prepare_with_selected_semantic_defaults(&bound, &selected)
                .err(),
            Some(SemanticQueryPreparationError::Unavailable)
        );
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    #[test]
    fn saved_opt_in_overrides_environment_and_recheck_rejects_changes() {
        let fixture = Fixture::new();
        let path = configured_fixture(&fixture, "semantic-opt-in.sqlite");
        setup(&path);
        let selected = defaults("1", "fictional-collection");
        register(&path, OWNER, &selected);
        let runtime = retained(&path);
        let bound = runtime
            .verify_private_retained_semantic_message("GET", ROUTE, &HEADERS)
            .unwrap();
        let observed = runtime
            .prepare_with_selected_semantic_defaults(&bound, &selected)
            .unwrap();
        let db = Connection::open(&path).unwrap();
        db.execute(
            "INSERT INTO user_search_settings(user_id,enabled) VALUES(?1,0)",
            [OWNER],
        )
        .unwrap();
        assert_eq!(
            observed.recheck_with_defaults(&selected),
            Err(SemanticQueryPreparationError::NotConfigured)
        );
        db.execute(
            "UPDATE user_search_settings SET enabled=1 WHERE user_id=?1",
            [OWNER],
        )
        .unwrap();
        let disabled_env = defaults("off", "fictional-collection");
        observed.recheck_with_defaults(&disabled_env).unwrap();
        let changed = defaults("1", "other-collection");
        assert_eq!(
            observed.recheck_with_defaults(&changed),
            Err(SemanticQueryPreparationError::Namespace(
                NamespaceObservationError::Unverified
            ))
        );
        db.execute(
            "UPDATE search_vector_namespace_v2 SET fingerprint=?1 WHERE user_id=?2",
            ("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", OWNER),
        )
        .unwrap();
        assert_eq!(
            observed.recheck_with_defaults(&selected),
            Err(SemanticQueryPreparationError::Namespace(
                NamespaceObservationError::CollectionConflict
            ))
        );
    }

    #[test]
    fn short_query_and_unsafe_collection_refuse_and_limit_caps() {
        let fixture = Fixture::new();
        let path = configured_fixture(&fixture, "semantic-request-refusal.sqlite");
        setup(&path);
        let selected = defaults("on", "bad/path");
        register(&path, OWNER, &selected);
        let runtime = retained(&path);
        let bound = runtime
            .verify_private_retained_semantic_message("GET", ROUTE, &HEADERS)
            .unwrap();
        assert_eq!(
            runtime
                .prepare_with_selected_semantic_defaults(&bound, &selected)
                .err(),
            Some(SemanticQueryPreparationError::UnsafeCollection)
        );
        let short = runtime
            .verify_private_retained_semantic_message(
                "GET",
                "/v1/search?scope=message&mode=semantic&q=x",
                &HEADERS,
            )
            .unwrap();
        assert_eq!(
            runtime
                .prepare_with_selected_semantic_defaults(&short, &selected)
                .err(),
            Some(SemanticQueryPreparationError::EmptyQuery)
        );
        let capped = runtime
            .verify_private_retained_semantic_message(
                "GET",
                "/v1/search?scope=message&q=fixture&limit=200&offset=9223372036854775807",
                &HEADERS,
            )
            .unwrap();
        let (_, params) = capped.rechecked_metadata_inputs(&runtime).unwrap();
        let id = ConfiguredCoverageIdentity {
            fingerprint: "a".repeat(32),
            collection: "safe".into(),
        };
        let result = metadata(OWNER, &id, params).unwrap();
        assert_eq!(result.limit, 200);
        assert_eq!(
            result.filter,
            json!({"must":[{"key":"user_id","match":{"value":OWNER}}]})
        );
    }
}

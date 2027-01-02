//! Backend-internal source-only token custody for the dormant exact
//! semantic provider request. Fixed legacy same-owner saved token fields,
//! configured-owner deployment fallback, no caller-supplied owner or token,
//! no auth-token reuse, raw getter, Debug, serialization, logging or send.
//! No route/transport/TLS/CA/mesh authority; there is no active caller.
use super::super::{observe_bound_snapshot, SemanticQueryPreparationError};
use super::{
    project_initial_identity, select_embedding_defaults, BoundEmbeddingSelection,
    EmbeddingSelectionError, SelectedEmbeddingDefaults,
};
use crate::{
    configured_owner_principal::VerifiedConfiguredOwner, search_request_params::python_strip,
    ReadStore,
};
use std::ffi::OsString;
use subtle::ConstantTimeEq;

const QDRANT_TOKEN: &str = "USERIO_SEARCH_QDRANT_TOKEN";
const EMBEDDING_TOKEN: &str = "USERIO_SEARCH_EMBEDDING_TOKEN";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ProviderCredentialCustodyError {
    Metadata(SemanticQueryPreparationError),
    Embedding(EmbeddingSelectionError),
    Unavailable,
    Changed,
}

#[derive(Default)]
struct SavedProviderTokens {
    qdrant: String,
    embedding: String,
}

fn read_saved_provider_tokens(
    store: &ReadStore,
    owner: &VerifiedConfiguredOwner<'_>,
) -> Result<SavedProviderTokens, ProviderCredentialCustodyError> {
    use ProviderCredentialCustodyError::Unavailable;
    let facts = owner.current_identity(store).map_err(|_| Unavailable)?;
    let mut statement=store.connection.prepare(
        "SELECT qdrant_token,embedding_token FROM main.user_search_settings WHERE user_id=?1 COLLATE BINARY LIMIT 2"
    ).map_err(|_|Unavailable)?;
    let mut rows = statement
        .query([facts.user_id()])
        .map_err(|_| Unavailable)?;
    let Some(row) = rows.next().map_err(|_| Unavailable)? else {
        return Ok(SavedProviderTokens::default());
    };
    let qdrant = row
        .get::<_, Option<String>>(0)
        .map_err(|_| Unavailable)?
        .unwrap_or_default();
    let embedding = row
        .get::<_, Option<String>>(1)
        .map_err(|_| Unavailable)?
        .unwrap_or_default();
    if rows.next().map_err(|_| Unavailable)?.is_some() {
        return Err(Unavailable);
    }
    Ok(SavedProviderTokens { qdrant, embedding })
}

// Each field independently follows legacy pick(): trimmed nonempty saved
// value wins; otherwise the configured owner's selected deployment value.
// The process selector is only invoked for absent/blank saved fields.
// Blank after fallback means no corresponding auth header, not a grant.
fn select_token(
    saved: &str,
    name: &str,
    select: &mut impl FnMut(&str) -> Option<OsString>,
) -> Result<String, ProviderCredentialCustodyError> {
    use ProviderCredentialCustodyError::Unavailable;
    let saved = python_strip(saved);
    let value = if saved.is_empty() {
        let deployment = select(name)
            .map(OsString::into_string)
            .transpose()
            .map_err(|_| Unavailable)?
            .unwrap_or_default();
        python_strip(&deployment).to_owned()
    } else {
        saved.to_owned()
    };
    // Never preserve malformed header controls for a future client. No
    // raw value or secret-specific failure detail leaves this module.
    if value.bytes().any(|b| matches!(b, b'\r' | b'\n' | 0)) {
        return Err(Unavailable);
    }
    Ok(value)
}

/// Unexported backend client-only values. No getter, Clone, Debug, Display,
/// serialization, callback or generic caller access. Empty values preserve
/// legacy optional auth header behavior. This is custody of selected values
/// only; it is not a request, TLS/peer proof, provider grant or readiness.
struct OpaqueProviderTokens {
    qdrant: String,
    embedding: String,
}

impl OpaqueProviderTokens {
    fn same_values(&self, other: &Self) -> bool {
        bool::from(
            self.qdrant.as_bytes().ct_eq(other.qdrant.as_bytes())
                & self.embedding.as_bytes().ct_eq(other.embedding.as_bytes()),
        )
    }
}

fn observe_tokens(
    embedding: &BoundEmbeddingSelection<'_, '_, '_, '_>,
    defaults: &SelectedEmbeddingDefaults,
    mut select: impl FnMut(&str) -> Option<OsString>,
) -> Result<OpaqueProviderTokens, ProviderCredentialCustodyError> {
    use ProviderCredentialCustodyError::*;
    let request = embedding.request;
    let runtime = request.runtime;
    let (owner, parameters) = request
        .bound
        .rechecked_metadata_inputs(runtime)
        .map_err(|_| Unavailable)?;
    let (retained, _) = runtime.retained_pair();
    let store = retained.service().store();
    // Only the exact retained same owner, same connection and same snapshot
    // for configured opt-in, namespace, selected model/pin and secret values.
    // The existing private metadata source is reused, not a second DB open.
    let snapshot = store
        .connection
        .unchecked_transaction()
        .map_err(|_| Unavailable)?;
    let result = (|| {
        let metadata = observe_bound_snapshot(store, owner, parameters, &defaults.query, &snapshot)
            .map_err(Metadata)?;
        if metadata != request.observed {
            return Err(Changed);
        }
        let selection = project_initial_identity(&metadata, defaults).map_err(Embedding)?;
        if selection != embedding.selected {
            return Err(Changed);
        }
        let saved = read_saved_provider_tokens(store, owner)?;
        let qdrant = select_token(&saved.qdrant, QDRANT_TOKEN, &mut select)?;
        let embedding = select_token(&saved.embedding, EMBEDDING_TOKEN, &mut select)?;
        Ok(OpaqueProviderTokens { qdrant, embedding })
    })();
    snapshot.rollback().map_err(|_| Unavailable)?;
    runtime
        .recheck_private_retained_semantic_message(request.bound)
        .map_err(|_| Unavailable)?;
    result
}

/// Bound to the exact actual semantic query and initial embedding selection.
/// There is deliberately no method to obtain, return or transmit a raw token,
/// and no active caller. A future backend provider transport must be separately
/// reviewed with actual endpoint/TLS/CA/mesh custody, and use only this scope;
/// it must never convert this into incoming-auth or public secret access.
pub(super) struct BoundProviderCredentialCustody<'borrow, 'embedding, 'query, 'store, 'request> {
    embedding: &'borrow BoundEmbeddingSelection<'embedding, 'query, 'store, 'request>,
    selected: OpaqueProviderTokens,
}

impl<'embedding, 'query, 'store, 'request>
    BoundEmbeddingSelection<'embedding, 'query, 'store, 'request>
{
    pub(super) fn select_private_provider_credentials<'borrow>(
        &'borrow self,
    ) -> Result<
        BoundProviderCredentialCustody<'borrow, 'embedding, 'query, 'store, 'request>,
        ProviderCredentialCustodyError,
    > {
        // Dormant production source only. This function is not invoked by
        // existing routes or tests; the exact process field selector is
        // constrained to legacy nonsecret defaults and two token names.
        self.request
            .runtime
            .recheck_private_retained_semantic_message(self.request.bound)
            .map_err(|_| ProviderCredentialCustodyError::Unavailable)?;
        let mut select = |name: &str| std::env::var_os(name);
        let defaults = select_embedding_defaults(&mut select)
            .map_err(ProviderCredentialCustodyError::Embedding)?;
        self.select_with_held_defaults(&defaults, select)
    }
    fn select_with_held_defaults<'borrow>(
        &'borrow self,
        defaults: &SelectedEmbeddingDefaults,
        select: impl FnMut(&str) -> Option<OsString>,
    ) -> Result<
        BoundProviderCredentialCustody<'borrow, 'embedding, 'query, 'store, 'request>,
        ProviderCredentialCustodyError,
    > {
        let selected = observe_tokens(self, defaults, select)?;
        Ok(BoundProviderCredentialCustody {
            embedding: self,
            selected,
        })
    }
}

impl BoundProviderCredentialCustody<'_, '_, '_, '_, '_> {
    pub(super) fn recheck(&self) -> Result<(), ProviderCredentialCustodyError> {
        self.embedding
            .request
            .runtime
            .recheck_private_retained_semantic_message(self.embedding.request.bound)
            .map_err(|_| ProviderCredentialCustodyError::Unavailable)?;
        let mut select = |name: &str| std::env::var_os(name);
        let defaults = select_embedding_defaults(&mut select)
            .map_err(ProviderCredentialCustodyError::Embedding)?;
        self.recheck_with_held_defaults(&defaults, select)
    }
    fn recheck_with_held_defaults(
        &self,
        defaults: &SelectedEmbeddingDefaults,
        select: impl FnMut(&str) -> Option<OsString>,
    ) -> Result<(), ProviderCredentialCustodyError> {
        let observed = observe_tokens(self.embedding, defaults, select)?;
        if !self.selected.same_values(&observed) {
            return Err(ProviderCredentialCustodyError::Changed);
        }
        Ok(())
    }
}

#[cfg(feature = "semantic-provider-endpoint")]
#[path = "semantic_provider_client_spec.rs"]
mod provider_client_spec;

#[cfg(test)]
mod tests {
    use super::super::super::super::super::super::tests::{
        configured_metadata::configured_fixture, Fixture,
    };
    use super::super::super::tests::{register, retained, setup, HEADERS, OWNER, ROUTE};
    use super::super::tests::selected;
    use super::*;
    use rusqlite::Connection;
    use std::{fs, path::Path};

    pub(super) fn setup_with_token_columns(path: &Path) {
        setup(path);
        let db = Connection::open(path).unwrap();
        let columns: Vec<String> = {
            let mut statement = db
                .prepare("PRAGMA table_info(user_search_settings)")
                .unwrap();
            let rows = statement.query_map([], |row| row.get(1)).unwrap();
            rows.collect::<Result<Vec<_>, _>>().unwrap()
        };
        // Test-owned fictional schema only, accommodate the older fixture
        // which intentionally did not include token columns.
        if !columns.iter().any(|c| c == "qdrant_token") {
            db.execute_batch(
                "ALTER TABLE user_search_settings ADD COLUMN qdrant_token TEXT NOT NULL DEFAULT ''",
            )
            .unwrap();
        }
        if !columns.iter().any(|c| c == "embedding_token") {
            db.execute_batch("ALTER TABLE user_search_settings ADD COLUMN embedding_token TEXT NOT NULL DEFAULT ''").unwrap();
        }
    }

    #[test]
    fn exact_same_owner_saved_field_wins_and_only_blank_falls_back() {
        let fixture = Fixture::new();
        let path = configured_fixture(&fixture, "provider-token-selection.sqlite");
        setup_with_token_columns(&path);
        let defaults = selected("v1", "fictional-http", "fictional-mesh", None);
        register(&path, OWNER, &defaults.query);
        let db = Connection::open(&path).unwrap();
        db.execute("INSERT INTO user_search_settings(user_id,enabled,dimensions,qdrant_token,embedding_token) VALUES(?1,1,1024,?2,?3)",
            (OWNER," fictional-saved-q "," \t ")).unwrap();
        db.execute("INSERT INTO user_search_settings(user_id,enabled,dimensions,qdrant_token,embedding_token) VALUES(?1,1,1024,?2,?3)",
            ("fictional-other","fictional-foreign-q","fictional-foreign-e")).unwrap();
        drop(db);
        let before = fs::read(&path).unwrap();
        let runtime = retained(&path);
        let bound = runtime
            .verify_private_retained_semantic_message("GET", ROUTE, &HEADERS)
            .unwrap();
        let request = runtime
            .prepare_with_selected_semantic_defaults(&bound, &defaults.query)
            .unwrap();
        let embedding = request
            .observe_with_selected_embedding_defaults(&defaults)
            .unwrap();
        let mut selected_names = Vec::new();
        let custody = embedding
            .select_with_held_defaults(&defaults, |name| {
                selected_names.push(name.to_owned());
                match name {
                    EMBEDDING_TOKEN => Some(" fictional-fallback-e ".into()),
                    _ => panic!("only blank field may fall back"),
                }
            })
            .unwrap();
        assert_eq!(selected_names, [EMBEDDING_TOKEN]);
        assert!(custody.selected.qdrant == "fictional-saved-q");
        assert!(custody.selected.embedding == "fictional-fallback-e");
        custody
            .recheck_with_held_defaults(&defaults, |name| match name {
                EMBEDDING_TOKEN => Some("fictional-fallback-e".into()),
                _ => panic!("wrong field"),
            })
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), before);
        let db = Connection::open(&path).unwrap();
        db.execute(
            "UPDATE user_search_settings SET qdrant_token=?1 WHERE user_id=?2",
            ("fictional-replaced-q", OWNER),
        )
        .unwrap();
        assert_eq!(
            custody.recheck_with_held_defaults(&defaults, |name| match name {
                EMBEDDING_TOKEN => Some("fictional-fallback-e".into()),
                _ => panic!("wrong field"),
            }),
            Err(ProviderCredentialCustodyError::Changed)
        );
    }

    #[test]
    fn absent_saved_row_optional_tokens_and_no_foreign_settings() {
        let fixture = Fixture::new();
        let path = configured_fixture(&fixture, "provider-token-fallback.sqlite");
        setup_with_token_columns(&path);
        let defaults = selected(
            "",
            "fictional-http",
            "fictional-mesh",
            Some("fictional-mesh-selection"),
        );
        register(&path, OWNER, &defaults.query);
        let db = Connection::open(&path).unwrap();
        db.execute("INSERT INTO user_search_settings(user_id,enabled,dimensions,qdrant_token,embedding_token) VALUES(?1,1,1024,?2,?3)",
            ("fictional-other","fictional-foreign-q","fictional-foreign-e")).unwrap();
        drop(db);
        let runtime = retained(&path);
        let bound = runtime
            .verify_private_retained_semantic_message("GET", ROUTE, &HEADERS)
            .unwrap();
        let request = runtime
            .prepare_with_selected_semantic_defaults(&bound, &defaults.query)
            .unwrap();
        let embedding = request
            .observe_with_selected_embedding_defaults(&defaults)
            .unwrap();
        let custody = embedding
            .select_with_held_defaults(&defaults, |name| match name {
                QDRANT_TOKEN => Some(" \t ".into()),
                EMBEDDING_TOKEN => None,
                _ => panic!("unexpected source"),
            })
            .unwrap();
        assert!(custody.selected.qdrant.is_empty() && custody.selected.embedding.is_empty());
        // This is still only custody of the two optional values. No HTTP
        // fallback or mesh operation exists when mesh was selected.
        assert_eq!(
            custody.recheck_with_held_defaults(&defaults, |name| match name {
                QDRANT_TOKEN => Some("fictional-new".into()),
                EMBEDDING_TOKEN => None,
                _ => panic!("unexpected source"),
            }),
            Err(ProviderCredentialCustodyError::Changed)
        );
    }

    #[test]
    fn metadata_refusal_precedes_token_selection_and_malformed_header_refused() {
        let fixture = Fixture::new();
        let path = configured_fixture(&fixture, "provider-token-refusal.sqlite");
        setup_with_token_columns(&path);
        let defaults = selected("v1", "fictional-http", "fictional-mesh", None);
        register(&path, OWNER, &defaults.query);
        let runtime = retained(&path);
        let bound = runtime
            .verify_private_retained_semantic_message("GET", ROUTE, &HEADERS)
            .unwrap();
        let request = runtime
            .prepare_with_selected_semantic_defaults(&bound, &defaults.query)
            .unwrap();
        let embedding = request
            .observe_with_selected_embedding_defaults(&defaults)
            .unwrap();
        assert_eq!(
            embedding
                .select_with_held_defaults(&defaults, |name| match name {
                    QDRANT_TOKEN => Some("fictional\nmalformed".into()),
                    _ => panic!("malformed token must refuse"),
                })
                .err(),
            Some(ProviderCredentialCustodyError::Unavailable)
        );
        let db = Connection::open(&path).unwrap();
        db.execute(
            "UPDATE search_vector_namespace_v2 SET fingerprint=?1 WHERE user_id=?2",
            ("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", OWNER),
        )
        .unwrap();
        assert!(matches!(
            embedding.select_with_held_defaults(&defaults, |_| panic!(
                "stale namespace must refuse before token selection"
            )),
            Err(ProviderCredentialCustodyError::Metadata(_))
        ));
    }
}

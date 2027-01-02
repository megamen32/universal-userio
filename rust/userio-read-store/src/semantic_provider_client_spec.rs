//! Dormant internal provider client shape from actual retained semantic
//! configuration and opaque backend token custody. Uses the existing pinned
//! provider-http endpoint validation only, not a duplicate parser. There is
//! no agent/send, body/vector, actual response receipt, CA contents, TLS
//! context, mesh socket/task receipt, credential getter or route activation.
use super::super::{
    select_embedding_defaults, EmbeddingSelectionError, InitialEmbeddingLeg,
    SelectedEmbeddingDefaults,
};
use super::{BoundProviderCredentialCustody, ProviderCredentialCustodyError};
use crate::search_request_params::{integer, python_strip};
use std::{ffi::OsString, path::PathBuf};
use userio_provider_http::semantic_endpoint_contract::{
    embedding_endpoint, qdrant_search_endpoint, EndpointScheme, SemanticHttpShapeError,
    UntrustedSemanticEndpoint,
};

#[path = "semantic_provider_ca_metadata.rs"]
mod ca_metadata;
use ca_metadata::{CaMetadataError, ProtectedCaMetadataWitness};
use userio_provider_http::semantic_tls_contract::SemanticTlsConfigError;

const QDRANT_CA: &str = "USERIO_SEARCH_QDRANT_CA";
const EMBEDDING_TIMEOUT: &str = "USERIO_SEARCH_EMBEDDING_TIMEOUT";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ProviderClientSpecError {
    Credential(ProviderCredentialCustodyError),
    Embedding(EmbeddingSelectionError),
    Endpoint(SemanticHttpShapeError),
    Ca(CaMetadataError),
    Tls(SemanticTlsConfigError),
    InvalidSelection,
    MeshCustodyUnavailable,
    ConfiguredCaWithoutHttps,
    Changed,
}

struct SelectedClientDefaults {
    embedding: SelectedEmbeddingDefaults,
    ca_path: Option<PathBuf>,
    embedding_timeout: Option<i64>,
}

fn select_client_defaults(
    mut select: impl FnMut(&str) -> Option<OsString>,
) -> Result<SelectedClientDefaults, ProviderClientSpecError> {
    use ProviderClientSpecError::*;
    let embedding = select_embedding_defaults(&mut select).map_err(Embedding)?;
    let ca_path = select(QDRANT_CA)
        .map(OsString::into_string)
        .transpose()
        .map_err(|_| InvalidSelection)?
        .and_then(|value| {
            let trimmed = python_strip(&value);
            (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
        });
    let selected_timeout = select(EMBEDDING_TIMEOUT)
        .map(OsString::into_string)
        .transpose()
        .map_err(|_| InvalidSelection)?;
    // Legacy parsed positive integer otherwise default180. Do not truncate
    // an unrepresentably large positive value into a different timeout.
    let embedding_timeout = match selected_timeout.as_deref().and_then(integer) {
        Some((false, magnitude)) if magnitude > 0 => {
            Some(i64::try_from(magnitude).map_err(|_| InvalidSelection)?)
        }
        _ => None,
    };
    Ok(SelectedClientDefaults {
        embedding,
        ca_path,
        embedding_timeout,
    })
}

#[derive(Eq, PartialEq)]
enum QdrantTrustSelection {
    PlainHttpNoTls,
    DefaultHttpsTrust,
    ProtectedConfiguredCa(ProtectedCaMetadataWitness),
}

fn selected_trust(
    endpoint: &UntrustedSemanticEndpoint,
    defaults: &SelectedClientDefaults,
) -> Result<QdrantTrustSelection, ProviderClientSpecError> {
    use ProviderClientSpecError::*;
    match (endpoint.scheme(), defaults.ca_path.as_deref()) {
        (EndpointScheme::PlainHttp, None) => Ok(QdrantTrustSelection::PlainHttpNoTls),
        (EndpointScheme::PlainHttp, Some(_)) => Err(ConfiguredCaWithoutHttps),
        (EndpointScheme::Https, None) => Ok(QdrantTrustSelection::DefaultHttpsTrust),
        (EndpointScheme::Https, Some(path)) => {
            // A configured but missing/unprotected CA must not silently
            // downgrade to default trust. Metadata proof only, no CA read.
            let witness = ProtectedCaMetadataWitness::observe_selected(path).map_err(Ca)?;
            Ok(QdrantTrustSelection::ProtectedConfiguredCa(witness))
        }
    }
}

struct ObservedClientSpec {
    qdrant: UntrustedSemanticEndpoint,
    embedding: UntrustedSemanticEndpoint,
    qdrant_trust: QdrantTrustSelection,
}

fn observe_client_spec(
    custody: &BoundProviderCredentialCustody<'_, '_, '_, '_, '_>,
    defaults: &SelectedClientDefaults,
    select_tokens: impl FnMut(&str) -> Option<OsString>,
) -> Result<ObservedClientSpec, ProviderClientSpecError> {
    use ProviderClientSpecError::*;
    // Real mesh socket/peer/task custody and exact None fallback receipt do
    // not exist. Never turn mesh selection into an HTTP client spec.
    if custody.embedding.selected.leg == InitialEmbeddingLeg::MeshAttemptRequired {
        return Err(MeshCustodyUnavailable);
    }
    custody
        .recheck_with_held_defaults(&defaults.embedding, select_tokens)
        .map_err(Credential)?;
    let request = custody.embedding.request;
    let observed = &request.observed;
    let qdrant = qdrant_search_endpoint(&observed.qdrant_url, &observed.identity.collection)
        .map_err(Endpoint)?;
    let embedding = embedding_endpoint(&observed.embedding_url, defaults.embedding_timeout)
        .map_err(Endpoint)?;
    let qdrant_trust = selected_trust(&qdrant, defaults)?;
    // The legacy embedding HTTP leg uses default trust when HTTPS. No
    // configured Qdrant CA or credential is repurposed for that endpoint.
    request
        .runtime
        .recheck_private_retained_semantic_message(request.bound)
        .map_err(|_| InvalidSelection)?;
    Ok(ObservedClientSpec {
        qdrant,
        embedding,
        qdrant_trust,
    })
}

/// Non-executable client spec coupled to the opaque credential custody.
/// No raw URL/token/CA getter, agent construction, redirect or send method.
/// Real transport must separately establish same-open CA contents/TLS and
/// use existing bounded provider-http response readers without redirects.
pub(super) struct BoundProviderClientSpec<'client, 'borrow, 'embedding, 'query, 'store, 'request> {
    custody: &'client BoundProviderCredentialCustody<'borrow, 'embedding, 'query, 'store, 'request>,
    observed: ObservedClientSpec,
}

impl<'borrow, 'embedding, 'query, 'store, 'request>
    BoundProviderCredentialCustody<'borrow, 'embedding, 'query, 'store, 'request>
{
    pub(super) fn select_private_provider_client_spec<'client>(
        &'client self,
    ) -> Result<
        BoundProviderClientSpec<'client, 'borrow, 'embedding, 'query, 'store, 'request>,
        ProviderClientSpecError,
    > {
        // Dormant source only, not used by any route or actual client call.
        if self.embedding.selected.leg == InitialEmbeddingLeg::MeshAttemptRequired {
            return Err(ProviderClientSpecError::MeshCustodyUnavailable);
        }
        let request = self.embedding.request;
        request
            .runtime
            .recheck_private_retained_semantic_message(request.bound)
            .map_err(|_| ProviderClientSpecError::InvalidSelection)?;
        let mut select = |name: &str| std::env::var_os(name);
        let defaults = select_client_defaults(&mut select)?;
        self.select_with_held_client_defaults(&defaults, select)
    }
    fn select_with_held_client_defaults<'client>(
        &'client self,
        defaults: &SelectedClientDefaults,
        select_tokens: impl FnMut(&str) -> Option<OsString>,
    ) -> Result<
        BoundProviderClientSpec<'client, 'borrow, 'embedding, 'query, 'store, 'request>,
        ProviderClientSpecError,
    > {
        let observed = observe_client_spec(self, defaults, select_tokens)?;
        Ok(BoundProviderClientSpec {
            custody: self,
            observed,
        })
    }
}

impl BoundProviderClientSpec<'_, '_, '_, '_, '_, '_> {
    pub(super) fn recheck(&self) -> Result<(), ProviderClientSpecError> {
        let request = self.custody.embedding.request;
        request
            .runtime
            .recheck_private_retained_semantic_message(request.bound)
            .map_err(|_| ProviderClientSpecError::InvalidSelection)?;
        let mut select = |name: &str| std::env::var_os(name);
        let defaults = select_client_defaults(&mut select)?;
        self.recheck_with_held_client_defaults(&defaults, select)
    }
    fn recheck_with_held_client_defaults(
        &self,
        defaults: &SelectedClientDefaults,
        select_tokens: impl FnMut(&str) -> Option<OsString>,
    ) -> Result<(), ProviderClientSpecError> {
        let observed = observe_client_spec(self.custody, defaults, select_tokens)?;
        // Raw endpoint values and collection are rechecked through the
        // exact retained request metadata in credential recheck; only
        // timeout/scheme and protected CA metadata are additional here.
        if observed.qdrant.scheme() != self.observed.qdrant.scheme()
            || observed.qdrant.timeout_seconds() != self.observed.qdrant.timeout_seconds()
            || observed.embedding.scheme() != self.observed.embedding.scheme()
            || observed.embedding.timeout_seconds() != self.observed.embedding.timeout_seconds()
            || observed.qdrant_trust != self.observed.qdrant_trust
        {
            return Err(ProviderClientSpecError::Changed);
        }
        if let QdrantTrustSelection::ProtectedConfiguredCa(witness) = &self.observed.qdrant_trust {
            let path = defaults
                .ca_path
                .as_deref()
                .ok_or(ProviderClientSpecError::Changed)?;
            witness
                .recheck_selected(path)
                .map_err(ProviderClientSpecError::Ca)?;
        }
        Ok(())
    }
}

#[path = "semantic_provider_tls_custody.rs"]
mod tls_custody;

#[cfg(test)]
mod tests {
    use super::super::super::super::super::super::super::tests::{
        configured_metadata::configured_fixture, Fixture,
    };
    use super::super::super::super::tests::{register, retained, HEADERS, OWNER, ROUTE};
    use super::super::{tests::setup_with_token_columns, EMBEDDING_TOKEN, QDRANT_TOKEN};
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt, path::Path};

    pub(super) fn selected(
        qdrant: &str,
        mesh: bool,
        ca: Option<&Path>,
        timeout: &str,
    ) -> SelectedClientDefaults {
        select_client_defaults(|name| match name {
            "USERIO_SEARCH_QDRANT_URL" => Some(qdrant.into()),
            "USERIO_SEARCH_QDRANT_COLLECTION" => Some("fictional-collection".into()),
            "USERIO_SEARCH_EMBEDDING_URL" => Some("https://embedding.fixture.invalid/v1".into()),
            "USERIO_SEARCH_EMBEDDING_MODEL" => Some("fictional-model".into()),
            "USERIO_SEARCH_EMBEDDING_DIMENSIONS" => Some("1024".into()),
            "USERIO_SEARCH_RESPONSE_IDENTITY_VERSION" => Some("v1".into()),
            "USERIO_SEARCH_EXPECTED_HTTP_MODEL" => Some("fictional-http".into()),
            "USERIO_SEARCH_EXPECTED_MESH_MODEL" => Some("fictional-mesh".into()),
            "USERIO_SEARCH_SEMANTIC_ENABLED" => Some("1".into()),
            "USERIO_MESH_CORE_SOCKET" => mesh.then(|| OsString::from("fictional-only")),
            QDRANT_CA => ca.map(|path| path.as_os_str().to_owned()),
            EMBEDDING_TIMEOUT => Some(timeout.into()),
            _ => panic!("unexpected nonsecret selector"),
        })
        .unwrap()
    }
    pub(super) fn tokens(name: &str) -> Option<OsString> {
        match name {
            QDRANT_TOKEN => Some("fictional-q".into()),
            EMBEDDING_TOKEN => None,
            _ => panic!("unexpected credential field"),
        }
    }

    #[test]
    fn actual_retained_client_shape_default_and_configured_ca_metadata() {
        let fixture = Fixture::new();
        let db_path = configured_fixture(&fixture, "provider-client-spec.sqlite");
        setup_with_token_columns(&db_path);
        let direct = selected("https://qdrant.fixture.invalid/", false, None, "17");
        register(&db_path, OWNER, &direct.embedding.query);
        let runtime = retained(&db_path);
        let bound = runtime
            .verify_private_retained_semantic_message("GET", ROUTE, &HEADERS)
            .unwrap();
        let request = runtime
            .prepare_with_selected_semantic_defaults(&bound, &direct.embedding.query)
            .unwrap();
        let embedding = request
            .observe_with_selected_embedding_defaults(&direct.embedding)
            .unwrap();
        let custody = embedding
            .select_with_held_defaults(&direct.embedding, tokens)
            .unwrap();
        let spec = custody
            .select_with_held_client_defaults(&direct, tokens)
            .unwrap();
        assert_eq!(spec.observed.qdrant.scheme(), EndpointScheme::Https);
        assert_eq!(spec.observed.qdrant.timeout_seconds(), 45);
        assert_eq!(spec.observed.embedding.scheme(), EndpointScheme::Https);
        assert_eq!(spec.observed.embedding.timeout_seconds(), 17);
        assert!(matches!(
            &spec.observed.qdrant_trust,
            QdrantTrustSelection::DefaultHttpsTrust
        ));
        spec.recheck_with_held_client_defaults(&direct, tokens)
            .unwrap();

        let path = db_path.with_file_name("fictional-ca-metadata");
        fs::write(&path, b"fictional metadata fixture, not a certificate").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let selected_ca = selected("https://qdrant.fixture.invalid/", false, Some(&path), "17");
        assert_eq!(
            spec.recheck_with_held_client_defaults(&selected_ca, tokens),
            Err(ProviderClientSpecError::Changed)
        );
        let configured = custody
            .select_with_held_client_defaults(&selected_ca, tokens)
            .unwrap();
        assert!(matches!(
            &configured.observed.qdrant_trust,
            QdrantTrustSelection::ProtectedConfiguredCa(_)
        ));
        configured
            .recheck_with_held_client_defaults(&selected_ca, tokens)
            .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
        assert_eq!(
            configured.recheck_with_held_client_defaults(&selected_ca, tokens),
            Err(ProviderClientSpecError::Ca(CaMetadataError::Unprotected))
        );
        let missing = selected(
            "https://qdrant.fixture.invalid/",
            false,
            Some(&db_path.with_file_name("missing-ca")),
            "17",
        );
        assert_eq!(
            custody
                .select_with_held_client_defaults(&missing, tokens)
                .err(),
            Some(ProviderClientSpecError::Ca(CaMetadataError::Unavailable))
        );
    }

    #[test]
    fn explicit_ca_on_plain_http_refuses_and_timeout_fallback() {
        let fixture = Fixture::new();
        let db_path = configured_fixture(&fixture, "provider-client-http.sqlite");
        setup_with_token_columns(&db_path);
        let direct = selected("http://qdrant.fixture.invalid", false, None, "bad");
        register(&db_path, OWNER, &direct.embedding.query);
        let runtime = retained(&db_path);
        let bound = runtime
            .verify_private_retained_semantic_message("GET", ROUTE, &HEADERS)
            .unwrap();
        let request = runtime
            .prepare_with_selected_semantic_defaults(&bound, &direct.embedding.query)
            .unwrap();
        let embedding = request
            .observe_with_selected_embedding_defaults(&direct.embedding)
            .unwrap();
        let custody = embedding
            .select_with_held_defaults(&direct.embedding, tokens)
            .unwrap();
        let spec = custody
            .select_with_held_client_defaults(&direct, tokens)
            .unwrap();
        assert!(matches!(
            &spec.observed.qdrant_trust,
            QdrantTrustSelection::PlainHttpNoTls
        ));
        assert_eq!(spec.observed.embedding.timeout_seconds(), 180);
        let selected_ca = selected(
            "http://qdrant.fixture.invalid",
            false,
            Some(Path::new("/fictional/never-opened")),
            "bad",
        );
        assert_eq!(
            custody
                .select_with_held_client_defaults(&selected_ca, tokens)
                .err(),
            Some(ProviderClientSpecError::ConfiguredCaWithoutHttps)
        );
    }

    #[test]
    fn mesh_selected_refuses_before_any_http_fallback_or_token_recheck() {
        let fixture = Fixture::new();
        let db_path = configured_fixture(&fixture, "provider-client-mesh.sqlite");
        setup_with_token_columns(&db_path);
        let defaults = selected("https://qdrant.fixture.invalid", true, None, "17");
        register(&db_path, OWNER, &defaults.embedding.query);
        let runtime = retained(&db_path);
        let bound = runtime
            .verify_private_retained_semantic_message("GET", ROUTE, &HEADERS)
            .unwrap();
        let request = runtime
            .prepare_with_selected_semantic_defaults(&bound, &defaults.embedding.query)
            .unwrap();
        let embedding = request
            .observe_with_selected_embedding_defaults(&defaults.embedding)
            .unwrap();
        let custody = embedding
            .select_with_held_defaults(&defaults.embedding, tokens)
            .unwrap();
        assert_eq!(
            custody
                .select_with_held_client_defaults(&defaults, |_| panic!("mesh must not fall back"))
                .err(),
            Some(ProviderClientSpecError::MeshCustodyUnavailable)
        );
    }
}

//! Same-open configured CA context source under the exact private provider
//! client spec. No CA/secret export, agent, request, handshake or activation.
use super::ca_metadata::ProtectedCaBytes;
use super::{
    select_client_defaults, BoundProviderClientSpec, ProviderClientSpecError, QdrantTrustSelection,
    SelectedClientDefaults,
};
use std::ffi::OsString;
use userio_provider_http::semantic_tls_contract::ConfiguredCaTlsContext;

/// Only the exact retained client spec can select Qdrant trust context.
/// Default is represented only for absent CA; configured roots are parsed
/// from the bounded same-open protected bytes, without default-root merge.
/// Neither this custody nor the opaque context is a verified TLS handshake.
enum QdrantTlsContext {
    PlainHttpNoTls,
    DefaultHttpsTrust,
    Configured {
        bytes: ProtectedCaBytes,
        context: ConfiguredCaTlsContext,
    },
}

impl QdrantTlsContext {
    fn same_selection(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::PlainHttpNoTls, Self::PlainHttpNoTls)
            | (Self::DefaultHttpsTrust, Self::DefaultHttpsTrust) => true,
            (Self::Configured { bytes: left, .. }, Self::Configured { bytes: right, .. }) => {
                left.same_bytes(right)
            }
            _ => false,
        }
    }
}

pub(super) struct BoundProviderTlsContext<
    'tls,
    'client,
    'borrow,
    'embedding,
    'query,
    'store,
    'request,
> {
    client: &'tls BoundProviderClientSpec<'client, 'borrow, 'embedding, 'query, 'store, 'request>,
    selected: QdrantTlsContext,
}

impl<'client, 'borrow, 'embedding, 'query, 'store, 'request>
    BoundProviderClientSpec<'client, 'borrow, 'embedding, 'query, 'store, 'request>
{
    pub(super) fn select_private_provider_tls_context<'tls>(
        &'tls self,
    ) -> Result<
        BoundProviderTlsContext<'tls, 'client, 'borrow, 'embedding, 'query, 'store, 'request>,
        ProviderClientSpecError,
    > {
        // Dormant production source, no active route or caller.
        let request = self.custody.embedding.request;
        request
            .runtime
            .recheck_private_retained_semantic_message(request.bound)
            .map_err(|_| ProviderClientSpecError::InvalidSelection)?;
        let mut select = |name: &str| std::env::var_os(name);
        let defaults = select_client_defaults(&mut select)?;
        self.select_with_held_tls_defaults(&defaults, select)
    }
    fn select_with_held_tls_defaults<'tls>(
        &'tls self,
        defaults: &SelectedClientDefaults,
        mut select_tokens: impl FnMut(&str) -> Option<OsString>,
    ) -> Result<
        BoundProviderTlsContext<'tls, 'client, 'borrow, 'embedding, 'query, 'store, 'request>,
        ProviderClientSpecError,
    > {
        use ProviderClientSpecError::*;
        self.recheck_with_held_client_defaults(defaults, &mut select_tokens)?;
        let selected = match &self.observed.qdrant_trust {
            QdrantTrustSelection::PlainHttpNoTls => QdrantTlsContext::PlainHttpNoTls,
            QdrantTrustSelection::DefaultHttpsTrust => QdrantTlsContext::DefaultHttpsTrust,
            QdrantTrustSelection::ProtectedConfiguredCa(witness) => {
                let path = defaults.ca_path.as_deref().ok_or(Changed)?;
                let bytes = witness.read_same_open(path).map_err(Ca)?;
                let context = bytes.configured_context().map_err(Tls)?;
                QdrantTlsContext::Configured { bytes, context }
            }
        };
        // Recheck actual owner/config/namespace/model/opaque tokens/endpoint
        // plus CA pathname again after reading/parsing. No bytes/context
        // leave this private, non-executable scope.
        self.recheck_with_held_client_defaults(defaults, &mut select_tokens)?;
        Ok(BoundProviderTlsContext {
            client: self,
            selected,
        })
    }
}

impl BoundProviderTlsContext<'_, '_, '_, '_, '_, '_, '_> {
    pub(super) fn recheck(&self) -> Result<(), ProviderClientSpecError> {
        let request = self.client.custody.embedding.request;
        request
            .runtime
            .recheck_private_retained_semantic_message(request.bound)
            .map_err(|_| ProviderClientSpecError::InvalidSelection)?;
        let mut select = |name: &str| std::env::var_os(name);
        let defaults = select_client_defaults(&mut select)?;
        self.recheck_with_held_tls_defaults(&defaults, select)
    }
    fn recheck_with_held_tls_defaults(
        &self,
        defaults: &SelectedClientDefaults,
        select_tokens: impl FnMut(&str) -> Option<OsString>,
    ) -> Result<(), ProviderClientSpecError> {
        let fresh = self
            .client
            .select_with_held_tls_defaults(defaults, select_tokens)?;
        if !self.selected.same_selection(&fresh.selected) {
            return Err(ProviderClientSpecError::Changed);
        }
        Ok(())
    }
}

#[path = "semantic_provider_http_agents.rs"]
mod provider_http_agents;

#[cfg(test)]
mod tests {
    use super::super::super::super::super::super::super::super::tests::{
        configured_metadata::configured_fixture, Fixture,
    };
    use super::super::super::super::super::tests::{register, retained, HEADERS, OWNER, ROUTE};
    use super::super::super::tests::setup_with_token_columns;
    use super::super::tests::{selected, tokens};
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};
    use userio_provider_http::semantic_tls_contract::SemanticTlsConfigError;
    #[test]
    fn retained_tls_context_uses_only_same_open_fictional_ca_and_never_falls_back() {
        let fixture = Fixture::new();
        let db_path = configured_fixture(&fixture, "provider-client-tls.sqlite");
        setup_with_token_columns(&db_path);
        let direct = selected("https://qdrant.fixture.invalid", false, None, "17");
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
        let default_spec = custody
            .select_with_held_client_defaults(&direct, tokens)
            .unwrap();
        let default_tls = default_spec
            .select_with_held_tls_defaults(&direct, tokens)
            .unwrap();
        assert!(matches!(
            &default_tls.selected,
            QdrantTlsContext::DefaultHttpsTrust
        ));
        default_tls
            .recheck_with_held_tls_defaults(&direct, tokens)
            .unwrap();

        let path = db_path.with_file_name("fictional-tls-ca");
        fs::write(
            &path,
            include_bytes!("../../userio-provider-http/tests/fixtures/semantic_fictional_ca.pem"),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let custom = selected("https://qdrant.fixture.invalid", false, Some(&path), "17");
        let custom_spec = custody
            .select_with_held_client_defaults(&custom, tokens)
            .unwrap();
        let custom_tls = custom_spec
            .select_with_held_tls_defaults(&custom, tokens)
            .unwrap();
        assert!(matches!(
            &custom_tls.selected,
            QdrantTlsContext::Configured { .. }
        ));
        custom_tls
            .recheck_with_held_tls_defaults(&custom, tokens)
            .unwrap();
        assert_eq!(
            custom_tls.recheck_with_held_tls_defaults(&direct, tokens),
            Err(ProviderClientSpecError::Changed)
        );

        fs::write(&path, b"fictional malformed CA").unwrap();
        assert!(custom_tls
            .recheck_with_held_tls_defaults(&custom, tokens)
            .is_err());
        let malformed_spec = custody
            .select_with_held_client_defaults(&custom, tokens)
            .unwrap();
        assert_eq!(
            malformed_spec
                .select_with_held_tls_defaults(&custom, tokens)
                .err(),
            Some(ProviderClientSpecError::Tls(
                SemanticTlsConfigError::InvalidPem
            ))
        );
    }
}

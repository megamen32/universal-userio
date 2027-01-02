//! Exact retained, dormant backend-only HTTP agent pair. Borrows actual
//! protected client/TLS context and opaque credential custody chain. No raw
//! token/URL/agent getter, header attachment, request, provider receipt,
//! network, public activation or handshake. Real effect caller still absent.
use super::super::{ProviderClientSpecError, SelectedClientDefaults};
use super::{BoundProviderTlsContext, QdrantTlsContext};
use std::ffi::OsString;
use userio_provider_http::{
    semantic_endpoint_contract::{EndpointScheme, UntrustedSemanticEndpoint},
    semantic_http_agent::{
        configure_semantic_http_builder, SemanticAgentError, SemanticAgentTrust,
    },
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ProviderAgentConstructionError {
    Tls(ProviderClientSpecError),
    Agent(SemanticAgentError),
}

struct AgentInputs<'a> {
    qdrant: &'a UntrustedSemanticEndpoint,
    qdrant_trust: SemanticAgentTrust<'a>,
    embedding: &'a UntrustedSemanticEndpoint,
    embedding_trust: SemanticAgentTrust<'a>,
}

impl BoundProviderTlsContext<'_, '_, '_, '_, '_, '_, '_> {
    fn agent_inputs(&self) -> AgentInputs<'_> {
        let qdrant_trust = match &self.selected {
            QdrantTlsContext::PlainHttpNoTls => SemanticAgentTrust::PlainHttpNoTls,
            QdrantTlsContext::DefaultHttpsTrust => SemanticAgentTrust::DefaultHttpsTrust,
            QdrantTlsContext::Configured { context, .. } => {
                SemanticAgentTrust::ConfiguredCa(context)
            }
        };
        // Legacy embedding HTTPS uses only default roots, never configured
        // Qdrant CA or its token. Plain HTTP is non-TLS, not a fallback.
        let embedding_trust = match self.client.observed.embedding.scheme() {
            EndpointScheme::Https => SemanticAgentTrust::DefaultHttpsTrust,
            EndpointScheme::PlainHttp => SemanticAgentTrust::PlainHttpNoTls,
        };
        AgentInputs {
            qdrant: &self.client.observed.qdrant,
            qdrant_trust,
            embedding: &self.client.observed.embedding,
            embedding_trust,
        }
    }

    #[cfg(test)]
    fn rechecked_agent_inputs(
        &self,
        defaults: &SelectedClientDefaults,
        select_tokens: impl FnMut(&str) -> Option<OsString>,
    ) -> Result<AgentInputs<'_>, ProviderAgentConstructionError> {
        self.recheck_with_held_tls_defaults(defaults, select_tokens)
            .map_err(ProviderAgentConstructionError::Tls)?;
        Ok(self.agent_inputs())
    }
}

// Owned inside this private backend composition, never exported across
// crates. The fictional variant exists only for synthetic runner tests.
enum PrivateSemanticAgent {
    Real(ureq::Agent),
    #[cfg(test)]
    Fictional,
}

/// Actual backend-only agent objects, tied by immutable borrow to the exact
/// TLS/client/token custody. No token values cross into provider-http, no
/// raw agent/URL getter. Not an executable request or provider permission.
pub(super) struct BoundSemanticHttpAgents<
    'agents,
    'tls,
    'client,
    'borrow,
    'embedding,
    'query,
    'store,
    'request,
> {
    tls: &'agents BoundProviderTlsContext<
        'tls,
        'client,
        'borrow,
        'embedding,
        'query,
        'store,
        'request,
    >,
    qdrant: PrivateSemanticAgent,
    embedding: PrivateSemanticAgent,
}

impl<'tls, 'client, 'borrow, 'embedding, 'query, 'store, 'request>
    BoundProviderTlsContext<'tls, 'client, 'borrow, 'embedding, 'query, 'store, 'request>
{
    pub(super) fn construct_private_semantic_http_agents<'agents>(
        &'agents self,
    ) -> Result<
        BoundSemanticHttpAgents<
            'agents,
            'tls,
            'client,
            'borrow,
            'embedding,
            'query,
            'store,
            'request,
        >,
        ProviderAgentConstructionError,
    > {
        // Dormant production source. No route or actual provider operation
        // calls this. Recheck exact source, opaque tokens and protected CA
        // bytes before and after constructing the two no-redirect agents.
        self.recheck()
            .map_err(ProviderAgentConstructionError::Tls)?;
        let inputs = self.agent_inputs();
        let qdrant = PrivateSemanticAgent::Real(
            configure_semantic_http_builder(inputs.qdrant, inputs.qdrant_trust)
                .map_err(ProviderAgentConstructionError::Agent)?
                .build(),
        );
        let embedding = PrivateSemanticAgent::Real(
            configure_semantic_http_builder(inputs.embedding, inputs.embedding_trust)
                .map_err(ProviderAgentConstructionError::Agent)?
                .build(),
        );
        self.recheck()
            .map_err(ProviderAgentConstructionError::Tls)?;
        Ok(BoundSemanticHttpAgents {
            tls: self,
            qdrant,
            embedding,
        })
    }
    #[cfg(test)]
    fn fictional_agents_with_held_defaults<'agents>(
        &'agents self,
        defaults: &SelectedClientDefaults,
        select_tokens: impl FnMut(&str) -> Option<OsString>,
    ) -> Result<
        BoundSemanticHttpAgents<
            'agents,
            'tls,
            'client,
            'borrow,
            'embedding,
            'query,
            'store,
            'request,
        >,
        ProviderAgentConstructionError,
    > {
        self.recheck_with_held_tls_defaults(defaults, select_tokens)
            .map_err(ProviderAgentConstructionError::Tls)?;
        Ok(BoundSemanticHttpAgents {
            tls: self,
            qdrant: PrivateSemanticAgent::Fictional,
            embedding: PrivateSemanticAgent::Fictional,
        })
    }
}

impl BoundSemanticHttpAgents<'_, '_, '_, '_, '_, '_, '_, '_> {
    pub(super) fn recheck(&self) -> Result<(), ProviderAgentConstructionError> {
        self.tls
            .recheck()
            .map_err(ProviderAgentConstructionError::Tls)
    }
}

#[path = "semantic_provider_embedding_request.rs"]
mod embedding_request;

#[cfg(test)]
mod tests {
    use super::super::super::super::super::super::super::super::super::tests::{
        configured_metadata::configured_fixture, Fixture,
    };
    use super::super::super::super::super::super::tests::{
        register, retained, HEADERS, OWNER, ROUTE,
    };
    use super::super::super::super::tests::setup_with_token_columns;
    use super::super::super::tests::{selected, tokens};
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[test]
    fn exact_retained_tls_agent_inputs_default_and_custom_only_for_qdrant() {
        let fixture = Fixture::new();
        let db_path = configured_fixture(&fixture, "provider-agent-inputs.sqlite");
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
        let spec = custody
            .select_with_held_client_defaults(&direct, tokens)
            .unwrap();
        let tls = spec.select_with_held_tls_defaults(&direct, tokens).unwrap();
        // Inspect only the actual source inputs; no real agent constructed
        // and no request in this test. Provider factory tests are fake.
        let inputs = tls.rechecked_agent_inputs(&direct, tokens).unwrap();
        assert_eq!(inputs.qdrant.timeout_seconds(), 45);
        assert_eq!(inputs.embedding.timeout_seconds(), 17);
        assert!(matches!(
            inputs.qdrant_trust,
            SemanticAgentTrust::DefaultHttpsTrust
        ));
        assert!(matches!(
            inputs.embedding_trust,
            SemanticAgentTrust::DefaultHttpsTrust
        ));

        let path = db_path.with_file_name("fictional-agent-ca");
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
        let inputs = custom_tls.rechecked_agent_inputs(&custom, tokens).unwrap();
        assert!(matches!(
            inputs.qdrant_trust,
            SemanticAgentTrust::ConfiguredCa(_)
        ));
        assert!(matches!(
            inputs.embedding_trust,
            SemanticAgentTrust::DefaultHttpsTrust
        ));
        assert!(custom_tls.rechecked_agent_inputs(&direct, tokens).is_err());
    }
}

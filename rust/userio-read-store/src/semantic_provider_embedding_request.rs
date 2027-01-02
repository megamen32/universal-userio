//! Dormant exact embedding request shape from actual retained semantic
//! query, selected model/batch and agent custody. No raw text/body getter,
//! serialization, token attachment, provider send/receipt or route activation.
//! Qdrant vector/body remains unavailable until an actual same-request
//! embedding response producer exists; never substitute a fictional vector.
use super::super::super::super::super::InitialEmbeddingLeg;
use super::super::BoundProviderTlsContext;
use super::{BoundSemanticHttpAgents, ProviderAgentConstructionError};
use userio_core::semantic_embedding_request::SemanticEmbeddingQueryShape;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum EmbeddingRequestShapeError {
    Agent(ProviderAgentConstructionError),
    Unavailable,
    Changed,
}

fn shape_from_actual_retained_query(
    tls: &BoundProviderTlsContext<'_, '_, '_, '_, '_, '_, '_>,
) -> Result<SemanticEmbeddingQueryShape, EmbeddingRequestShapeError> {
    // Exact previously selected identity from the actual retained semantic
    // request. No caller-supplied model, text, owner, vector or batch.
    let embedding = tls.client.custody.embedding;
    let selected = &embedding.selected;
    if selected.leg != InitialEmbeddingLeg::DirectHttp || selected.batch_size != 1 {
        return Err(EmbeddingRequestShapeError::Unavailable);
    }
    let request = embedding.request;
    request
        .bound
        .rechecked_embedding_request_shape(request.runtime, &selected.model)
        .map_err(|_| EmbeddingRequestShapeError::Unavailable)
}

/// Fixed two-field model/input shape coupled to the exact actual agent pair.
/// No getter, Debug, Clone, Serialize, request/transport method or authority.
pub(super) struct BoundEmbeddingRequestShape<
    'body,
    'agents,
    'tls,
    'client,
    'borrow,
    'embedding,
    'query,
    'store,
    'request,
> {
    agents: &'body BoundSemanticHttpAgents<
        'agents,
        'tls,
        'client,
        'borrow,
        'embedding,
        'query,
        'store,
        'request,
    >,
    shape: SemanticEmbeddingQueryShape,
    // One fixed attempt on this retained opaque request; never replay an
    // unknown or failed effect through the same receipt.
    attempted: std::cell::Cell<bool>,
}

impl<'agents, 'tls, 'client, 'borrow, 'embedding, 'query, 'store, 'request>
    BoundSemanticHttpAgents<'agents, 'tls, 'client, 'borrow, 'embedding, 'query, 'store, 'request>
{
    pub(super) fn prepare_private_embedding_request_shape<'body>(
        &'body self,
    ) -> Result<
        BoundEmbeddingRequestShape<
            'body,
            'agents,
            'tls,
            'client,
            'borrow,
            'embedding,
            'query,
            'store,
            'request,
        >,
        EmbeddingRequestShapeError,
    > {
        // Dormant production source: same exact agent/TLS/opaque token
        // custody, no header or actual provider request. Recheck before
        // and after the pure request-shape computation.
        self.recheck().map_err(EmbeddingRequestShapeError::Agent)?;
        let shape = shape_from_actual_retained_query(self.tls)?;
        self.recheck().map_err(EmbeddingRequestShapeError::Agent)?;
        Ok(BoundEmbeddingRequestShape {
            agents: self,
            shape,
            attempted: std::cell::Cell::new(false),
        })
    }
}

impl BoundEmbeddingRequestShape<'_, '_, '_, '_, '_, '_, '_, '_, '_> {
    pub(super) fn recheck(&self) -> Result<(), EmbeddingRequestShapeError> {
        self.agents
            .recheck()
            .map_err(EmbeddingRequestShapeError::Agent)?;
        let shape = shape_from_actual_retained_query(self.agents.tls)?;
        if shape != self.shape {
            return Err(EmbeddingRequestShapeError::Changed);
        }
        Ok(())
    }
}

#[path = "semantic_provider_embedding_post.rs"]
mod embedding_post;

#[cfg(test)]
mod tests {
    use super::super::super::super::super::super::super::super::super::super::tests::{
        configured_metadata::configured_fixture, Fixture,
    };
    use super::super::super::super::super::super::super::tests::{
        register, retained, HEADERS, OWNER,
    };
    use super::super::super::super::super::tests::setup_with_token_columns;
    use super::super::super::super::tests::{selected, tokens};
    use super::*;
    use userio_core::semantic_embedding_request::single_query_embedding_shape;

    #[test]
    fn actual_retained_selected_model_and_ordered_query_shape_without_real_agent() {
        let fixture = Fixture::new();
        let db_path = configured_fixture(&fixture, "provider-embedding-request-shape.sqlite");
        setup_with_token_columns(&db_path);
        let direct = selected("https://qdrant.fixture.invalid", false, None, "17");
        register(&db_path, OWNER, &direct.embedding.query);
        let runtime = retained(&db_path);
        let route="/v1/search?q=%20First%20Fixture%20&scope=message&mode=semantic&q=ignored&model=fictional-other-model";
        let bound = runtime
            .verify_private_retained_semantic_message("GET", route, &HEADERS)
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
        // Full retained synthetic recheck, then actual pure source; no
        // real Ureq agent construction, header attachment or provider call.
        tls.recheck_with_held_tls_defaults(&direct, tokens).unwrap();
        let shape = shape_from_actual_retained_query(&tls).unwrap();
        assert!(shape == single_query_embedding_shape("fictional-model", "First Fixture").unwrap());
        assert!(
            shape
                != single_query_embedding_shape("fictional-other-model", "First Fixture").unwrap()
        );
        assert!(shape != single_query_embedding_shape("fictional-model", "ignored").unwrap());
    }
}

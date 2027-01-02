//! Actual dormant backend-only fixed embedding POST source. Private
//! retained proof, endpoint, agent, model/input and opaque token are held in
//! this same composition. No getter, arbitrary URL/method, public effect,
//! route activation, logging, provider/receipt claim outside this custody.
use super::super::PrivateSemanticAgent;
use super::{
    shape_from_actual_retained_query, BoundEmbeddingRequestShape, EmbeddingRequestShapeError,
};
use serde::Serialize;
use userio_core::{
    semantic_embedding_request::legacy_embedding_endpoint,
    semantic_embedding_response::{
        normalize_embedding_response_with_expected_model, EmbeddingResponseError,
    },
};
use userio_provider_http::{
    semantic_endpoint_contract::{
        SemanticHttpShapeError, UntrustedSemanticEndpoint, UntrustedSemanticHttpEnvelope,
    },
    semantic_http_agent::decode_semantic_http_response,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum EmbeddingPostError {
    Proof(EmbeddingRequestShapeError),
    Unavailable,
    Http(SemanticHttpShapeError),
    Response(EmbeddingResponseError),
    Changed,
    AlreadyAttempted,
}

// Only local serialization of the actual retained model/input. The
// underlying opaque shape/body has no getter, Debug or Serialize.
#[derive(Serialize)]
struct WireEmbeddingBody<'a> {
    model: &'a str,
    input: &'a [String; 1],
}

// Private fixed input; no external caller or arbitrary URL/token/body
// parameters. The runner is internal, and synthetic injection is test only.
struct PrivateEmbeddingPostInput<'a> {
    endpoint: &'a UntrustedSemanticEndpoint,
    target: String,
    token: &'a str,
    body: Vec<u8>,
}

trait EmbeddingPostRunner {
    fn post(
        &mut self,
        input: &PrivateEmbeddingPostInput<'_>,
    ) -> Result<UntrustedSemanticHttpEnvelope, EmbeddingPostError>;
}
struct UreqEmbeddingPostRunner<'a> {
    agent: &'a ureq::Agent,
}
impl EmbeddingPostRunner for UreqEmbeddingPostRunner<'_> {
    fn post(
        &mut self,
        input: &PrivateEmbeddingPostInput<'_>,
    ) -> Result<UntrustedSemanticHttpEnvelope, EmbeddingPostError> {
        // Fixed POST only, using the same private agent configured with
        // no redirects/proxy and exact timeout/TLS policy. No raw token
        // ever crosses the provider crate boundary or leaves this method.
        let request = self
            .agent
            .post(&input.target)
            .set("Content-Type", "application/json");
        let request = if input.token.is_empty() {
            request
        } else {
            request.set("Authorization", &format!("Bearer {}", input.token))
        };
        let response = match request.send_bytes(&input.body) {
            Ok(response) => response,
            Err(ureq::Error::Status(_, response)) => response,
            Err(ureq::Error::Transport(_)) => {
                return Err(EmbeddingPostError::Http(
                    SemanticHttpShapeError::EmbeddingsUnreachable,
                ))
            }
        };
        // Exact endpoint operation dispatch, bounded decompressed response
        // reader; error/redirect status refuses without exposing body.
        decode_semantic_http_response(input.endpoint, response.status(), response.into_reader())
            .map_err(EmbeddingPostError::Http)
    }
}

fn private_post_input<'a>(
    request: &'a BoundEmbeddingRequestShape<'_, '_, '_, '_, '_, '_, '_, '_, '_>,
) -> Result<PrivateEmbeddingPostInput<'a>, EmbeddingPostError> {
    let tls = request.agents.tls;
    let embedding = tls.client.custody.embedding;
    let selected = &embedding.selected;
    let retained = embedding.request;
    let body = retained
        .bound
        .rechecked_backend_embedding_post_body(retained.runtime, &selected.model)
        .map_err(|_| EmbeddingPostError::Unavailable)?;
    if body.shape != request.shape {
        return Err(EmbeddingPostError::Changed);
    }
    let token = &tls.client.custody.selected.embedding;
    // Refuse malformed header metadata, no error message/value leakage.
    if token.bytes().any(|b| b < 0x20 || b == 0x7f || b >= 0x80) {
        return Err(EmbeddingPostError::Unavailable);
    }
    let body = serde_json::to_vec(&WireEmbeddingBody {
        model: &body.model,
        input: &body.input,
    })
    .map_err(|_| EmbeddingPostError::Unavailable)?;
    // Exactly the same pure suffix function used when the retained
    // endpoint was checked; no caller URL/path input or raw endpoint getter.
    let target = legacy_embedding_endpoint(&retained.observed.embedding_url);
    if !tls
        .client
        .observed
        .embedding
        .confirms_embedding_target(&target)
    {
        return Err(EmbeddingPostError::Changed);
    }
    Ok(PrivateEmbeddingPostInput {
        endpoint: &tls.client.observed.embedding,
        target,
        token,
        body,
    })
}

/// Actual fixed POST response receipt, private and borrowed from its exact
/// request shape. A real production instance is constructed only after
/// the internal Ureq effect and selected pin/dimension/batch validation.
/// No vector getter, Debug, Serialize, Qdrant send or authorization.
pub(super) struct BoundEmbeddingPostReceipt<
    'receipt,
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
    request: &'receipt BoundEmbeddingRequestShape<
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
    status: u16,
    vector: Vec<f64>,
    // One Qdrant attempt may consume this exact response; no replay.
    qdrant_attempted: std::cell::Cell<bool>,
}

impl<'body, 'agents, 'tls, 'client, 'borrow, 'embedding, 'query, 'store, 'request>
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
    >
{
    pub(super) fn execute_private_embedding_post<'receipt>(
        &'receipt self,
    ) -> Result<
        BoundEmbeddingPostReceipt<
            'receipt,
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
        EmbeddingPostError,
    > {
        // Dormant production effect source only, not called by any route.
        let agent = match &self.agents.embedding {
            PrivateSemanticAgent::Real(agent) => agent,
            #[cfg(test)]
            PrivateSemanticAgent::Fictional => return Err(EmbeddingPostError::Unavailable),
        };
        self.execute_with_runner(&mut UreqEmbeddingPostRunner { agent }, || {
            self.recheck().map_err(EmbeddingPostError::Proof)
        })
    }

    fn execute_with_runner<'receipt>(
        &'receipt self,
        runner: &mut impl EmbeddingPostRunner,
        mut recheck: impl FnMut() -> Result<(), EmbeddingPostError>,
    ) -> Result<
        BoundEmbeddingPostReceipt<
            'receipt,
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
        EmbeddingPostError,
    > {
        if self.attempted.get() {
            return Err(EmbeddingPostError::AlreadyAttempted);
        }
        recheck()?;
        let input = private_post_input(self)?;
        // Last check of the actual retained proof/config/opaque tokens/CA
        // and exact first-query shape before the only fixed effect.
        recheck()?;
        // Mark before the only actual or synthetic runner call; no retry
        // even if the outcome is unavailable or validation fails.
        if self.attempted.replace(true) {
            return Err(EmbeddingPostError::AlreadyAttempted);
        }
        let envelope = runner.post(&input)?;
        // Do not emit a receipt if the retained request changed during the
        // call. Even a valid provider response cannot supply authority.
        recheck()?;
        let (status, response) = envelope.into_untrusted_parts();
        if !(200..300).contains(&status) {
            return Err(EmbeddingPostError::Http(
                SemanticHttpShapeError::EmbeddingsHttp(status),
            ));
        }
        let selected = &self.agents.tls.client.custody.embedding.selected;
        let mut batch = normalize_embedding_response_with_expected_model(
            selected.response_pin.as_deref(),
            selected.dimensions,
            selected.batch_size,
            &response,
        )
        .map_err(EmbeddingPostError::Response)?;
        if batch.len() != 1 {
            return Err(EmbeddingPostError::Response(
                EmbeddingResponseError::IncompleteBatch,
            ));
        }
        let vector = batch.pop().ok_or(EmbeddingPostError::Unavailable)?;
        recheck()?;
        Ok(BoundEmbeddingPostReceipt {
            request: self,
            status,
            vector,
            qdrant_attempted: std::cell::Cell::new(false),
        })
    }
}

impl BoundEmbeddingPostReceipt<'_, '_, '_, '_, '_, '_, '_, '_, '_, '_> {
    pub(super) fn recheck(&self) -> Result<(), EmbeddingPostError> {
        self.request.recheck().map_err(EmbeddingPostError::Proof)
    }
}

// This dormant entry is intentionally kept inside the verified configured
// search subtree. No route dispatch or external caller can reach it.
// The only possible success is the actual same-request provider receipt
// consumed with its scoped coverage and original hybrid selection.
use super::super::super::super::super::super::InitialEmbeddingLeg;
use crate::{
    read_process_startup::{
        combined_selection::combined_runtime::PrivateCombinedReadRuntime,
        trusted_composition::{
            configured_search_admission::{
                configured_semantic_admission::BoundConfiguredSemanticMessage, refused,
            },
            NativeReadReply,
        },
    },
    search_request_params::SemanticMessageMode,
};

impl PrivateCombinedReadRuntime {
    pub(in crate::read_process_startup::trusted_composition::configured_search_admission) fn execute_private_retained_semantic_response(
        &self,
        bound: &BoundConfiguredSemanticMessage<'_, '_>,
    ) -> Result<NativeReadReply, NativeReadReply> {
        // Refuse unsupported/default-all/fuzzy/empty requests before any
        // new config selection, SQL coverage or provider work.
        if let Some(reply) = self.try_private_unconfigured_semantic_response(bound)? {
            return Ok(reply);
        }
        if let Some(reply) = self.try_private_configured_semantic_fallback(bound)? {
            return Ok(reply);
        }
        bound.require_private_exact_response_mode(self)?;
        // Any missing configuration, namespace or coverage proof is not a
        // successful empty provider result or an authorized text fallback.
        let query = self
            .prepare_private_semantic_query_metadata(bound)
            .map_err(|_| refused(503, "search unavailable"))?;
        let coverage = query
            .observe_private_semantic_response_coverage()
            .map_err(|_| refused(503, "search unavailable"))?;
        let (_, parameters) = bound.rechecked_metadata_inputs(self)?;
        let hybrid_exact = match parameters.mode {
            SemanticMessageMode::Semantic => None,
            SemanticMessageMode::Hybrid => Some(bound.select_private_hybrid_exact_rowids(self)?),
        };
        let embedding = query
            .observe_initial_embedding_selection()
            .map_err(|_| refused(503, "search unavailable"))?;
        // Never skip the required mesh attempt or read provider token fields
        // when there is no actual supported transport for this selection.
        if embedding.selected.leg != InitialEmbeddingLeg::DirectHttp {
            return Err(refused(503, "search unavailable"));
        }
        let credentials = embedding
            .select_private_provider_credentials()
            .map_err(|_| refused(503, "search unavailable"))?;
        // Known unsupported keyed Qdrant must refuse even before embedding
        // POST. The existing final Qdrant method independently rechecks it.
        qdrant_post::require_safe_production_api_key(&credentials.selected.qdrant)
            .map_err(|_| refused(503, "search unavailable"))?;
        let spec = credentials
            .select_private_provider_client_spec()
            .map_err(|_| refused(503, "search unavailable"))?;
        let tls = spec
            .select_private_provider_tls_context()
            .map_err(|_| refused(503, "search unavailable"))?;
        let agents = tls
            .construct_private_semantic_http_agents()
            .map_err(|_| refused(503, "search unavailable"))?;
        let request = agents
            .prepare_private_embedding_request_shape()
            .map_err(|_| refused(503, "search unavailable"))?;
        // Each effect has its own full identity/config/token/CA/request
        // recheck bracket, one-attempt guard and bounded response validator.
        let receipt = match request.execute_private_embedding_post() {
            Ok(receipt) => receipt,
            Err(error) => {
                return request.finish_private_embedding_failure(error, hybrid_exact, coverage)
            }
        };
        let response = match receipt.execute_private_qdrant_post() {
            Ok(response) => response,
            Err(error) => {
                return receipt.finish_private_qdrant_failure(error, hybrid_exact, coverage)
            }
        };
        response
            .finish_private_semantic_response(hybrid_exact, coverage)
            .map_err(|_| refused(503, "search unavailable"))
    }
}

#[path = "semantic_provider_qdrant_post.rs"]
mod qdrant_post;

#[path = "semantic_provider_failure_fallback.rs"]
mod failure_fallback;

#[cfg(test)]
#[path = "semantic_provider_embedding_post_tests.rs"]
mod tests;

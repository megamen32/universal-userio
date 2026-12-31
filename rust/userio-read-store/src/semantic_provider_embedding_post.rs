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
        let receipt = request
            .execute_private_embedding_post()
            .map_err(|_| refused(503, "search unavailable"))?;
        let response = receipt
            .execute_private_qdrant_post()
            .map_err(|_| refused(503, "search unavailable"))?;
        response
            .finish_private_semantic_response(hybrid_exact, coverage)
            .map_err(|_| refused(503, "search unavailable"))
    }
}

#[path = "semantic_provider_qdrant_post.rs"]
mod qdrant_post;

#[cfg(test)]
mod tests {
    use super::super::super::super::super::super::super::super::super::super::super::tests::{
        configured_metadata::configured_fixture, Fixture,
    };
    use super::super::super::super::super::super::super::super::tests::{
        register, retained, HEADERS, OWNER,
    };
    use super::super::super::super::super::super::tests::setup_with_token_columns;
    use super::super::super::super::super::tests::selected;
    use super::*;
    use std::{ffi::OsString, io::Cursor};

    fn tokens(name: &str) -> Option<OsString> {
        match name {
            "USERIO_SEARCH_QDRANT_TOKEN" => Some("fictional-q-token".into()),
            "USERIO_SEARCH_EMBEDDING_TOKEN" => Some("fictional-embedding-token".into()),
            _ => panic!("unrecognized fictional selector"),
        }
    }

    struct FakeRunner {
        calls: usize,
        response_model: &'static str,
        status: u16,
    }
    impl EmbeddingPostRunner for FakeRunner {
        fn post(
            &mut self,
            input: &PrivateEmbeddingPostInput<'_>,
        ) -> Result<UntrustedSemanticHttpEnvelope, EmbeddingPostError> {
            self.calls += 1;
            assert_eq!(
                input.target,
                "https://embedding.fixture.invalid/v1/embeddings"
            );
            assert!(input.endpoint.confirms_embedding_target(&input.target));
            assert!(input.token == "fictional-embedding-token");
            let body: serde_json::Value = serde_json::from_slice(&input.body).unwrap();
            assert_eq!(
                body,
                serde_json::json!({"model":"fictional-model","input":["First Fixture"]})
            );
            let mut vector = vec![0.0; 1024];
            vector[0] = 3.0;
            vector[1] = 4.0;
            let response=serde_json::to_vec(&serde_json::json!({"model":self.response_model,"data":[{"index":0,"embedding":vector}]})).unwrap();
            decode_semantic_http_response(input.endpoint, self.status, Cursor::new(response))
                .map_err(EmbeddingPostError::Http)
        }
    }

    #[test]
    fn actual_orchestrator_refuses_unsupported_request_and_foreign_runtime_before_effects() {
        let fixture = Fixture::new();
        let db_path = configured_fixture(&fixture, "orchestration-refusal.sqlite");
        let other_path = configured_fixture(&fixture, "orchestration-other.sqlite");
        setup_with_token_columns(&db_path);
        setup_with_token_columns(&other_path);
        let runtime = retained(&db_path);
        let other = retained(&other_path);
        // No selected semantic configuration or provider agent exists.
        for route in [
            "/v1/search?q=fixture&scope=message&mode=semantic",
            "/v1/search?q=fixture&scope=message&mode=hybrid&match_type=fuzzy",
        ] {
            let bound = runtime
                .verify_private_retained_semantic_message("GET", route, &HEADERS)
                .unwrap();
            let refused = runtime
                .execute_private_retained_semantic_response(&bound)
                .err()
                .unwrap();
            assert_eq!(refused.status, 503);
        }
        let bound = runtime
            .verify_private_retained_semantic_message(
                "GET",
                "/v1/search?q=fixture&scope=message&mode=semantic&match_type=exact",
                &HEADERS,
            )
            .unwrap();
        assert!(other
            .execute_private_retained_semantic_response(&bound)
            .is_err());
    }

    #[test]
    fn exact_retained_fixed_post_same_request_receipt_and_no_replay_fake_runner_only() {
        let fixture = Fixture::new();
        let db_path = configured_fixture(&fixture, "private-embedding-post.sqlite");
        setup_with_token_columns(&db_path);
        let direct = selected("https://qdrant.fixture.invalid", false, None, "17");
        register(&db_path, OWNER, &direct.embedding.query);
        let runtime = retained(&db_path);
        let route="/v1/search?q=%20First%20Fixture%20&scope=message&mode=semantic&q=ignored&model=fictional-other";
        let bound = runtime
            .verify_private_retained_semantic_message("GET", route, &HEADERS)
            .unwrap();
        let query = runtime
            .prepare_with_selected_semantic_defaults(&bound, &direct.embedding.query)
            .unwrap();
        let embedding = query
            .observe_with_selected_embedding_defaults(&direct.embedding)
            .unwrap();
        let credentials = embedding
            .select_with_held_defaults(&direct.embedding, tokens)
            .unwrap();
        let spec = credentials
            .select_with_held_client_defaults(&direct, tokens)
            .unwrap();
        let tls = spec.select_with_held_tls_defaults(&direct, tokens).unwrap();
        let agents = tls
            .fictional_agents_with_held_defaults(&direct, tokens)
            .unwrap();
        let shape = shape_from_actual_retained_query(&tls).unwrap();
        let request = BoundEmbeddingRequestShape {
            agents: &agents,
            shape,
            attempted: std::cell::Cell::new(false),
        };
        let check = || {
            tls.recheck_with_held_tls_defaults(&direct, tokens)
                .map_err(|_| EmbeddingPostError::Unavailable)?;
            let shape =
                shape_from_actual_retained_query(&tls).map_err(EmbeddingPostError::Proof)?;
            if shape != request.shape {
                return Err(EmbeddingPostError::Changed);
            }
            Ok(())
        };
        let mut runner = FakeRunner {
            calls: 0,
            response_model: "fictional-http",
            status: 200,
        };
        let receipt = request.execute_with_runner(&mut runner, check).unwrap();
        assert_eq!(runner.calls, 1);
        assert!(std::ptr::eq(receipt.request, &request));
        assert_eq!(receipt.status, 200);
        assert_eq!(receipt.vector.len(), 1024);
        assert!((receipt.vector[0] - 0.6).abs() < 1e-12 && (receipt.vector[1] - 0.8).abs() < 1e-12);
        assert_eq!(
            request
                .execute_with_runner(&mut runner, || panic!("one attempt only"))
                .err(),
            Some(EmbeddingPostError::AlreadyAttempted)
        );
        assert_eq!(runner.calls, 1);
        // No real agent exists in this synthetic pair even if the production
        // method is mistakenly selected by a test caller.
        assert_eq!(
            request.execute_private_embedding_post().err(),
            Some(EmbeddingPostError::Unavailable)
        );

        let make_request = || BoundEmbeddingRequestShape {
            agents: &agents,
            shape: shape_from_actual_retained_query(&tls).unwrap(),
            attempted: std::cell::Cell::new(false),
        };
        let wrong = make_request();
        let mut wrong_runner = FakeRunner {
            calls: 0,
            response_model: "fictional-wrong-pin",
            status: 200,
        };
        assert_eq!(
            wrong
                .execute_with_runner(&mut wrong_runner, || {
                    tls.recheck_with_held_tls_defaults(&direct, tokens)
                        .map_err(|_| EmbeddingPostError::Unavailable)
                })
                .err(),
            Some(EmbeddingPostError::Response(
                EmbeddingResponseError::IdentityMismatch
            ))
        );
        assert_eq!(wrong_runner.calls, 1);
        assert_eq!(
            wrong
                .execute_with_runner(&mut wrong_runner, || panic!("no retry on invalid response"))
                .err(),
            Some(EmbeddingPostError::AlreadyAttempted)
        );

        let stale = make_request();
        let mut stale_runner = FakeRunner {
            calls: 0,
            response_model: "fictional-http",
            status: 200,
        };
        let mut checks = 0;
        assert_eq!(
            stale
                .execute_with_runner(&mut stale_runner, || {
                    checks += 1;
                    if checks == 3 {
                        return Err(EmbeddingPostError::Changed);
                    }
                    tls.recheck_with_held_tls_defaults(&direct, tokens)
                        .map_err(|_| EmbeddingPostError::Unavailable)
                })
                .err(),
            Some(EmbeddingPostError::Changed)
        );
        assert_eq!(stale_runner.calls, 1);
        assert_eq!(
            stale
                .execute_with_runner(&mut stale_runner, || panic!("no retry after effect"))
                .err(),
            Some(EmbeddingPostError::AlreadyAttempted)
        );
    }
}

//! Actual dormant fixed Qdrant POST source under the same retained semantic
//! request and exact embedding response receipt. Candidate output is still
//! untrusted until independent scoped current-row verification. No public
//! endpoint/token/vector getter, receipt exposure, route or activation.
//! IMPORTANT: Ureq 2.12.1 debug prelude redacts Authorization/Cookie only,
//! not Qdrant's legacy api-key. Until reviewed log-redaction custody exists,
//! actual nonempty api-key is refused before wire, never renamed to Bearer.
use super::super::super::PrivateSemanticAgent;
use super::{BoundEmbeddingPostReceipt, EmbeddingPostError};
use serde::Serialize;
use serde_json::Value;
use userio_core::semantic_qdrant_response::{
    reduce_untrusted_qdrant_search_response, QdrantSearchError, UntrustedQdrantCandidate,
};
use userio_provider_http::{
    semantic_endpoint_contract::{
        qdrant_search_target_text, SemanticHttpShapeError, UntrustedSemanticEndpoint,
        UntrustedSemanticHttpEnvelope,
    },
    semantic_http_agent::decode_semantic_http_response,
};

// Candidate has no caller and cannot replace the default guarded path.
#[cfg(all(feature = "semantic-qdrant-keyed-reqwest", target_os = "linux"))]
#[path = "semantic_provider_qdrant_keyed_candidate.rs"]
mod keyed_candidate;
#[path = "semantic_result_rank_plan.rs"]
mod result_rank_plan;

const API_KEY_HEADER: &str = "api-key";

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum QdrantPostError {
    Proof(EmbeddingPostError),
    Unavailable,
    Changed,
    AlreadyAttempted,
    ApiKeyRedactionUnavailable,
    Http(SemanticHttpShapeError),
    Response(QdrantSearchError),
}

#[derive(Serialize)]
struct WireQdrantBody<'a> {
    vector: &'a [f64],
    limit: u16,
    with_payload: bool,
    filter: &'a Value,
}

// Private fixed input from exact same-request embedding vector and retained
// Qdrant metadata. No raw getters or arbitrary path/token/vector arguments.
struct PrivateQdrantPostInput<'a> {
    endpoint: &'a UntrustedSemanticEndpoint,
    target: String,
    api_key: &'a str,
    api_key_header: Option<&'static str>,
    body: Vec<u8>,
}

trait QdrantPostRunner {
    fn post(
        &mut self,
        input: &PrivateQdrantPostInput<'_>,
    ) -> Result<UntrustedSemanticHttpEnvelope, QdrantPostError>;
}
struct UreqQdrantPostRunner<'a> {
    agent: &'a ureq::Agent,
}

// Exact legacy optional api-key semantics. The current pinned HTTP client
// cannot guarantee redaction of this header in logs, so only absent/empty
// value is executable in this dormant source. Never silently omit a
// configured nonempty key or replace it with a different auth scheme.
pub(super) fn require_safe_production_api_key(api_key: &str) -> Result<(), QdrantPostError> {
    if !api_key.is_empty() {
        return Err(QdrantPostError::ApiKeyRedactionUnavailable);
    }
    Ok(())
}

impl QdrantPostRunner for UreqQdrantPostRunner<'_> {
    fn post(
        &mut self,
        input: &PrivateQdrantPostInput<'_>,
    ) -> Result<UntrustedSemanticHttpEnvelope, QdrantPostError> {
        require_safe_production_api_key(input.api_key)?;
        if input.api_key_header.is_some() {
            return Err(QdrantPostError::ApiKeyRedactionUnavailable);
        }
        // Tokenless exact legacy path only. No auth header when absent.
        // Fixed agent already disables redirects, proxy and recycled
        // connections; no caller URL/path or raw token export.
        let request = self
            .agent
            .post(&input.target)
            .set("Content-Type", "application/json");
        let response = match request.send_bytes(&input.body) {
            Ok(response) => response,
            Err(ureq::Error::Status(_, response)) => response,
            Err(ureq::Error::Transport(_)) => {
                return Err(QdrantPostError::Http(
                    SemanticHttpShapeError::QdrantUnreachable,
                ))
            }
        };
        decode_semantic_http_response(input.endpoint, response.status(), response.into_reader())
            .map_err(QdrantPostError::Http)
    }
}

fn private_qdrant_post_input<'a>(
    receipt: &'a BoundEmbeddingPostReceipt<'_, '_, '_, '_, '_, '_, '_, '_, '_, '_>,
) -> Result<PrivateQdrantPostInput<'a>, QdrantPostError> {
    let tls = receipt.request.agents.tls;
    let embedding = tls.client.custody.embedding;
    let retained = embedding.request;
    let metadata = &retained.observed;
    let request = &metadata.request;
    // The vector is only the private same-request normalized receipt,
    // never caller-provided. Recheck exact selected dimension and status.
    if !(200..300).contains(&receipt.status)
        || embedding.selected.batch_size != 1
        || receipt.vector.len() != embedding.selected.dimensions
        || receipt.vector.iter().any(|value| !value.is_finite())
        || request.method != "POST"
        || request.timeout_seconds != 45
        || !request.with_payload
        || !(1..=200).contains(&request.limit)
    {
        return Err(QdrantPostError::Changed);
    }
    let expected_path = format!(
        "/collections/{}/points/search",
        metadata.identity.collection
    );
    if request.path != expected_path {
        return Err(QdrantPostError::Changed);
    }
    let target = qdrant_search_target_text(&metadata.qdrant_url, &metadata.identity.collection)
        .map_err(QdrantPostError::Http)?;
    let endpoint = &tls.client.observed.qdrant;
    if !endpoint.confirms_qdrant_target(&target) {
        return Err(QdrantPostError::Changed);
    }
    let api_key = &tls.client.custody.selected.qdrant;
    if api_key.bytes().any(|b| b < 0x20 || b == 0x7f || b >= 0x80) {
        return Err(QdrantPostError::Unavailable);
    }
    let body = serde_json::to_vec(&WireQdrantBody {
        vector: &receipt.vector,
        limit: request.limit,
        with_payload: request.with_payload,
        filter: &request.filter,
    })
    .map_err(|_| QdrantPostError::Unavailable)?;
    Ok(PrivateQdrantPostInput {
        endpoint,
        target,
        api_key,
        api_key_header: (!api_key.is_empty()).then_some(API_KEY_HEADER),
        body,
    })
}

/// Actual fixed Qdrant response receipt remains an untrusted candidate set.
/// The current scoped live-row/identity/body-version/permission producer
/// is a separate required step. No candidate/body/vector getter or grant.
pub(super) struct BoundQdrantCandidateResponse<
    'response,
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
    embedding: &'response BoundEmbeddingPostReceipt<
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
    candidates: Vec<UntrustedQdrantCandidate>,
}

impl<'receipt, 'body, 'agents, 'tls, 'client, 'borrow, 'embedding, 'query, 'store, 'request>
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
    >
{
    pub(super) fn execute_private_qdrant_post<'response>(
        &'response self,
    ) -> Result<
        BoundQdrantCandidateResponse<
            'response,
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
        QdrantPostError,
    > {
        // Dormant production source. Refuse nonempty API key before
        // constructing any request, and before the actual runner.
        require_safe_production_api_key(&self.request.agents.tls.client.custody.selected.qdrant)?;
        let agent = match &self.request.agents.qdrant {
            PrivateSemanticAgent::Real(agent) => agent,
            #[cfg(test)]
            PrivateSemanticAgent::Fictional => return Err(QdrantPostError::Unavailable),
        };
        self.execute_qdrant_with_runner(&mut UreqQdrantPostRunner { agent }, || {
            self.recheck().map_err(QdrantPostError::Proof)
        })
    }

    fn execute_qdrant_with_runner<'response>(
        &'response self,
        runner: &mut impl QdrantPostRunner,
        mut recheck: impl FnMut() -> Result<(), QdrantPostError>,
    ) -> Result<
        BoundQdrantCandidateResponse<
            'response,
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
        QdrantPostError,
    > {
        if self.qdrant_attempted.get() {
            return Err(QdrantPostError::AlreadyAttempted);
        }
        recheck()?;
        let input = private_qdrant_post_input(self)?;
        recheck()?;
        if self.qdrant_attempted.replace(true) {
            return Err(QdrantPostError::AlreadyAttempted);
        }
        let envelope = runner.post(&input)?;
        recheck()?;
        let (status, response) = envelope.into_untrusted_parts();
        // Exact search-specific reducer: only 200, strict finite score and
        // stable highest-score dedup. Even actual provider response cannot
        // prove current owner/row/conversation/hash/access from payload.
        let candidates = reduce_untrusted_qdrant_search_response(status, &response)
            .map_err(QdrantPostError::Response)?;
        recheck()?;
        Ok(BoundQdrantCandidateResponse {
            embedding: self,
            candidates,
        })
    }
}

impl BoundQdrantCandidateResponse<'_, '_, '_, '_, '_, '_, '_, '_, '_, '_, '_> {
    pub(super) fn recheck(&self) -> Result<(), QdrantPostError> {
        self.embedding.recheck().map_err(QdrantPostError::Proof)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{EmbeddingPostRunner,PrivateEmbeddingPostInput,shape_from_actual_retained_query,BoundEmbeddingRequestShape};
    use super::super::super::super::super::super::tests::selected;
    use super::super::super::super::super::super::super::tests::setup_with_token_columns;
    use super::super::super::super::super::super::super::super::super::tests::{retained,register,OWNER,HEADERS};
    use super::super::super::super::super::super::super::super::super::super::super::super::tests::{configured_metadata::configured_fixture,Fixture};
    use std::{ffi::OsString,io::Cursor};

    fn tokens(name: &str) -> Option<OsString> {
        match name {
            "USERIO_SEARCH_QDRANT_TOKEN" => Some("fictional-api-key".into()),
            "USERIO_SEARCH_EMBEDDING_TOKEN" => Some("fictional-embedding-token".into()),
            _ => panic!("unexpected fictional selector"),
        }
    }

    struct FakeEmbedding;
    impl EmbeddingPostRunner for FakeEmbedding {
        fn post(
            &mut self,
            input: &PrivateEmbeddingPostInput<'_>,
        ) -> Result<UntrustedSemanticHttpEnvelope, EmbeddingPostError> {
            assert!(input.token == "fictional-embedding-token");
            let mut vector = vec![0.0; 1024];
            vector[0] = 3.0;
            vector[1] = 4.0;
            let response=serde_json::to_vec(&serde_json::json!({"model":"fictional-http","data":[{"index":0,"embedding":vector}]})).unwrap();
            decode_semantic_http_response(input.endpoint, 200, Cursor::new(response))
                .map_err(EmbeddingPostError::Http)
        }
    }

    struct FakeQdrant {
        calls: usize,
        status: u16,
        expected_key: &'static str,
    }
    impl QdrantPostRunner for FakeQdrant {
        fn post(
            &mut self,
            input: &PrivateQdrantPostInput<'_>,
        ) -> Result<UntrustedSemanticHttpEnvelope, QdrantPostError> {
            self.calls += 1;
            assert_eq!(API_KEY_HEADER, "api-key");
            assert!(input.api_key == self.expected_key);
            assert_eq!(
                input.api_key_header,
                (!self.expected_key.is_empty()).then_some("api-key")
            );
            assert_eq!(
                input.target,
                "https://qdrant.fixture.invalid/collections/fictional-collection/points/search"
            );
            assert!(input.endpoint.confirms_qdrant_target(&input.target));
            let body: Value = serde_json::from_slice(&input.body).unwrap();
            assert_eq!(body.as_object().unwrap().len(), 4);
            assert_eq!(body["limit"], 21);
            assert_eq!(body["with_payload"], true);
            assert_eq!(
                body["filter"],
                serde_json::json!({"must":[{"key":"user_id","match":{"value":OWNER}},{"key":"conversation_id","match":{"any":["a","b","a"]}}]})
            );
            let vector = body["vector"].as_array().unwrap();
            assert_eq!(vector.len(), 1024);
            assert!(
                (vector[0].as_f64().unwrap() - 0.6).abs() < 1e-12
                    && (vector[1].as_f64().unwrap() - 0.8).abs() < 1e-12
            );
            let response=serde_json::to_vec(&serde_json::json!({"status":"ok","result":[
                {"score":0.1,"payload":{"message_rowid":7,"message_id":"fictional-old","conversation_id":"a","body_sha256":"fictional-version"}},
                {"score":0.4,"payload":{"message_rowid":7,"message_id":"fictional-current","conversation_id":"a","body_sha256":"fictional-version"}},
                {"score":0.2,"payload":{"message_rowid":8,"message_id":"fictional-other","conversation_id":"b","body_sha256":"fictional-version"}}
            ]})).unwrap();
            decode_semantic_http_response(input.endpoint, self.status, Cursor::new(response))
                .map_err(QdrantPostError::Http)
        }
    }

    #[test]
    fn exact_same_embedding_receipt_fixed_body_and_untrusted_candidate_response_fake_only() {
        let fixture = Fixture::new();
        let db_path = configured_fixture(&fixture, "private-qdrant-post.sqlite");
        setup_with_token_columns(&db_path);
        let direct = selected("https://qdrant.fixture.invalid", false, None, "17");
        register(&db_path, OWNER, &direct.embedding.query);
        let runtime = retained(&db_path);
        let route="/v1/search?q=First%20Fixture&scope=message&mode=semantic&limit=5&offset=2&conversation_ids=a,b,a&user_id=fictional-other";
        let bound = runtime
            .verify_private_retained_semantic_message("GET", route, &HEADERS)
            .unwrap();
        let query = runtime
            .prepare_with_selected_semantic_defaults(&bound, &direct.embedding.query)
            .unwrap();
        let embedding = query
            .observe_with_selected_embedding_defaults(&direct.embedding)
            .unwrap();
        let credential = embedding
            .select_with_held_defaults(&direct.embedding, tokens)
            .unwrap();
        let spec = credential
            .select_with_held_client_defaults(&direct, tokens)
            .unwrap();
        let tls = spec.select_with_held_tls_defaults(&direct, tokens).unwrap();
        let agents = tls
            .fictional_agents_with_held_defaults(&direct, tokens)
            .unwrap();
        let make_request = || BoundEmbeddingRequestShape {
            agents: &agents,
            shape: shape_from_actual_retained_query(&tls).unwrap(),
            attempted: std::cell::Cell::new(false),
        };
        let check_embedding = || {
            tls.recheck_with_held_tls_defaults(&direct, tokens)
                .map_err(|_| EmbeddingPostError::Unavailable)
        };
        let check_qdrant = || {
            tls.recheck_with_held_tls_defaults(&direct, tokens)
                .map_err(|_| QdrantPostError::Unavailable)
        };

        let request = make_request();
        let receipt = request
            .execute_with_runner(&mut FakeEmbedding, check_embedding)
            .unwrap();
        // Nonempty Qdrant api-key cannot reach even a real runner until
        // actual end-to-end redaction exists; no omitted auth or Bearer hack.
        assert_eq!(
            receipt.execute_private_qdrant_post().err(),
            Some(QdrantPostError::ApiKeyRedactionUnavailable)
        );
        assert!(require_safe_production_api_key("").is_ok());
        assert_eq!(
            require_safe_production_api_key("fictional-api-key"),
            Err(QdrantPostError::ApiKeyRedactionUnavailable)
        );
        let mut runner = FakeQdrant {
            calls: 0,
            status: 200,
            expected_key: "fictional-api-key",
        };
        let response = receipt
            .execute_qdrant_with_runner(&mut runner, check_qdrant)
            .unwrap();
        assert_eq!(runner.calls, 1);
        assert!(std::ptr::eq(response.embedding, &receipt));
        assert_eq!(response.candidates.len(), 2);
        assert_eq!(response.candidates[0].message_rowid, "7");
        assert_eq!(response.candidates[0].message_id, "fictional-current");
        assert_eq!(
            receipt
                .execute_qdrant_with_runner(&mut runner, || panic!("one attempt"))
                .err(),
            Some(QdrantPostError::AlreadyAttempted)
        );

        let request = make_request();
        let receipt = request
            .execute_with_runner(&mut FakeEmbedding, check_embedding)
            .unwrap();
        let mut not_search_success = FakeQdrant {
            calls: 0,
            status: 201,
            expected_key: "fictional-api-key",
        };
        assert_eq!(
            receipt
                .execute_qdrant_with_runner(&mut not_search_success, check_qdrant)
                .err(),
            Some(QdrantPostError::Response(QdrantSearchError::Http(201)))
        );
        assert_eq!(not_search_success.calls, 1);
        assert_eq!(
            receipt
                .execute_qdrant_with_runner(&mut not_search_success, || panic!(
                    "no retry on non200"
                ))
                .err(),
            Some(QdrantPostError::AlreadyAttempted)
        );

        let request = make_request();
        let receipt = request
            .execute_with_runner(&mut FakeEmbedding, check_embedding)
            .unwrap();
        let mut stale = FakeQdrant {
            calls: 0,
            status: 200,
            expected_key: "fictional-api-key",
        };
        let mut checks = 0;
        assert_eq!(
            receipt
                .execute_qdrant_with_runner(&mut stale, || {
                    checks += 1;
                    if checks == 3 {
                        return Err(QdrantPostError::Changed);
                    }
                    check_qdrant()
                })
                .err(),
            Some(QdrantPostError::Changed)
        );
        assert_eq!(stale.calls, 1);

        // The genuinely tokenless legacy branch is not refused for auth.
        // This synthetic pair still has no real Agent or network runner.
        let tokenless = |name: &str| match name {
            "USERIO_SEARCH_QDRANT_TOKEN" => None,
            "USERIO_SEARCH_EMBEDDING_TOKEN" => Some("fictional-embedding-token".into()),
            _ => panic!("unexpected fictional selector"),
        };
        let custody = embedding
            .select_with_held_defaults(&direct.embedding, tokenless)
            .unwrap();
        let spec = custody
            .select_with_held_client_defaults(&direct, tokenless)
            .unwrap();
        let tls = spec
            .select_with_held_tls_defaults(&direct, tokenless)
            .unwrap();
        let agents = tls
            .fictional_agents_with_held_defaults(&direct, tokenless)
            .unwrap();
        let request = BoundEmbeddingRequestShape {
            agents: &agents,
            shape: shape_from_actual_retained_query(&tls).unwrap(),
            attempted: std::cell::Cell::new(false),
        };
        let receipt = request
            .execute_with_runner(&mut FakeEmbedding, || {
                tls.recheck_with_held_tls_defaults(&direct, tokenless)
                    .map_err(|_| EmbeddingPostError::Unavailable)
            })
            .unwrap();
        assert_eq!(
            receipt.execute_private_qdrant_post().err(),
            Some(QdrantPostError::Unavailable)
        );
        let mut runner = FakeQdrant {
            calls: 0,
            status: 200,
            expected_key: "",
        };
        let response = receipt
            .execute_qdrant_with_runner(&mut runner, || {
                tls.recheck_with_held_tls_defaults(&direct, tokenless)
                    .map_err(|_| QdrantPostError::Unavailable)
            })
            .unwrap();
        assert_eq!(response.candidates.len(), 2);
        assert_eq!(runner.calls, 1);
    }
}

//! Optional Linux-only private candidate, dormant pending independent review
//! and exact feature CI. The existing production keyed guard stays unchanged.
//! No public client, endpoint, credential, request or response getter.
use super::super::super::super::super::QdrantTlsContext;
use super::{
    private_qdrant_post_input, BoundEmbeddingPostReceipt, BoundQdrantCandidateResponse,
    PrivateQdrantPostInput, QdrantPostError, QdrantPostRunner, API_KEY_HEADER,
};
use reqwest::{
    blocking::Client,
    header::{HeaderValue, CONTENT_TYPE},
};
use std::time::Duration;
use userio_provider_http::{
    semantic_endpoint_contract::{
        EndpointScheme, SemanticHttpShapeError, UntrustedSemanticHttpEnvelope,
    },
    semantic_http_agent::decode_semantic_http_response,
    semantic_tls_contract::{configure_keyed_reqwest_tls, KeyedHttpsTrust},
};

// No formatting/logging of the value. The pinned http HeaderValue masks
// Debug and preserves sensitivity through clone and HeaderMap insertion.
// The audited reqwest/hyper graph has no enabled wire tracing and the
// optional raw connection verbose wrapper is explicitly disabled below.
fn sensitive_header(input: &PrivateQdrantPostInput<'_>) -> Result<HeaderValue, QdrantPostError> {
    if input.api_key.is_empty() || input.api_key_header != Some(API_KEY_HEADER) {
        return Err(QdrantPostError::Unavailable);
    }
    let mut value = HeaderValue::from_bytes(input.api_key.as_bytes())
        .map_err(|_| QdrantPostError::Unavailable)?;
    value.set_sensitive(true);
    Ok(value)
}

fn checked_https_input(input: &PrivateQdrantPostInput<'_>) -> Result<(), QdrantPostError> {
    if input.endpoint.scheme() != EndpointScheme::Https
        || !input.endpoint.confirms_qdrant_target(&input.target)
        || input.endpoint.timeout_seconds() != 45
    {
        return Err(QdrantPostError::Changed);
    }
    Ok(())
}

struct KeyedCandidateRunner {
    client: Client,
}

impl QdrantPostRunner for KeyedCandidateRunner {
    fn post(
        &mut self,
        input: &PrivateQdrantPostInput<'_>,
    ) -> Result<UntrustedSemanticHttpEnvelope, QdrantPostError> {
        checked_https_input(input)?;
        let value = sensitive_header(input)?;
        let response = self
            .client
            .post(&input.target)
            .header(CONTENT_TYPE, "application/json")
            .header(API_KEY_HEADER, value)
            .timeout(Duration::from_secs(input.endpoint.timeout_seconds()))
            .body(input.body.clone())
            .send()
            .map_err(|_| QdrantPostError::Http(SemanticHttpShapeError::QdrantUnreachable))?;
        decode_semantic_http_response(input.endpoint, response.status().as_u16(), response)
            .map_err(QdrantPostError::Http)
    }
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
    // Deliberately private, no caller, even with candidate feature enabled.
    // The existing guarded Ureq method is not modified or redirected here.
    fn execute_unreviewed_keyed_candidate<'response>(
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
        if self.qdrant_attempted.get() {
            return Err(QdrantPostError::AlreadyAttempted);
        }
        self.recheck().map_err(QdrantPostError::Proof)?;
        let input = private_qdrant_post_input(self)?;
        checked_https_input(&input)?;
        // Validate the actual held token before constructing any client.
        let _ = sensitive_header(&input)?;
        let trust = match &self.request.agents.tls.selected {
            QdrantTlsContext::PlainHttpNoTls => return Err(QdrantPostError::Unavailable),
            QdrantTlsContext::DefaultHttpsTrust => KeyedHttpsTrust::DefaultAbsentCa,
            QdrantTlsContext::Configured { context, .. } => KeyedHttpsTrust::Configured(context),
        };
        let duration = Duration::from_secs(input.endpoint.timeout_seconds());
        let builder = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .referer(false)
            .pool_max_idle_per_host(0)
            .connection_verbose(false)
            .http1_only()
            .https_only(true)
            .timeout(duration)
            .connect_timeout(duration);
        let client = configure_keyed_reqwest_tls(builder, trust)
            .map_err(|_| QdrantPostError::Unavailable)?
            .build()
            .map_err(|_| QdrantPostError::Unavailable)?;
        self.recheck().map_err(QdrantPostError::Proof)?;
        // Existing same-request pre/post and one-attempt custody; output
        // remains an untrusted candidate set, never live-row admission.
        self.execute_qdrant_with_runner(&mut KeyedCandidateRunner { client }, || {
            self.recheck().map_err(QdrantPostError::Proof)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::{blocking::Request, header::HeaderMap, Method, Url};
    use userio_provider_http::semantic_endpoint_contract::qdrant_search_endpoint;

    const SENTINEL: &str = "fictional-test-sentinel-not-a-secret";

    #[test]
    fn sensitive_key_survives_header_map_clone_and_request_debug_without_export() {
        let endpoint = qdrant_search_endpoint("https://fixture.invalid", "fictional").unwrap();
        let input = PrivateQdrantPostInput {
            endpoint: &endpoint,
            target: "https://fixture.invalid/collections/fictional/points/search".into(),
            api_key: SENTINEL,
            api_key_header: Some(API_KEY_HEADER),
            body: b"{}".to_vec(),
        };
        checked_https_input(&input).unwrap();
        let header = sensitive_header(&input).unwrap();
        assert!(header.is_sensitive());
        assert!(!format!("{header:?}").contains(SENTINEL));
        let mut headers = HeaderMap::new();
        headers.insert(API_KEY_HEADER, header);
        let cloned = headers.clone();
        assert!(cloned[API_KEY_HEADER].is_sensitive());
        assert!(!format!("{cloned:?}").contains(SENTINEL));
        let mut request = Request::new(Method::POST, Url::parse(&input.target).unwrap());
        *request.headers_mut() = cloned;
        assert!(request.headers()[API_KEY_HEADER].is_sensitive());
        assert!(!format!("{request:?}").contains(SENTINEL));
        // No actual Client construction, wire, logger mutation or provider.
    }

    struct FakeRunner;

    impl QdrantPostRunner for FakeRunner {
        fn post(
            &mut self,
            input: &PrivateQdrantPostInput<'_>,
        ) -> Result<UntrustedSemanticHttpEnvelope, QdrantPostError> {
            checked_https_input(input)?;
            let header = sensitive_header(input)?;
            assert!(header.is_sensitive());
            // Only fictional diagnostic formatting; never a process logger.
            assert!(!format!("{header:?}").contains(SENTINEL));
            decode_semantic_http_response(input.endpoint, 200, br#"{"result":[]}"#.as_slice())
                .map_err(QdrantPostError::Http)
        }
    }

    #[test]
    fn fake_runner_refuses_absent_malformed_plain_or_changed_candidate() {
        let endpoint = qdrant_search_endpoint("https://fixture.invalid", "fictional").unwrap();
        let plain = qdrant_search_endpoint("http://fixture.invalid", "fictional").unwrap();
        let mut input = PrivateQdrantPostInput {
            endpoint: &endpoint,
            target: "https://fixture.invalid/collections/fictional/points/search".into(),
            api_key: SENTINEL,
            api_key_header: Some(API_KEY_HEADER),
            body: b"{}".to_vec(),
        };
        assert!(FakeRunner.post(&input).is_ok());
        input.api_key = "";
        assert!(FakeRunner.post(&input).is_err());
        input.api_key = "invalid\nfictional";
        assert!(FakeRunner.post(&input).is_err());
        input.api_key = SENTINEL;
        input.api_key_header = None;
        assert!(FakeRunner.post(&input).is_err());
        input.api_key_header = Some(API_KEY_HEADER);
        input.endpoint = &plain;
        input.target = "http://fixture.invalid/collections/fictional/points/search".into();
        assert!(FakeRunner.post(&input).is_err());
        input.endpoint = &endpoint;
        input.target = "https://other.invalid/collections/fictional/points/search".into();
        assert!(FakeRunner.post(&input).is_err());
    }
}

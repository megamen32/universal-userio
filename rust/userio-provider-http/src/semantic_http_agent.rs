//! Dormant pinned HTTP agent construction for the exact semantic endpoint
//! shape and selected trust mode. No token, header, URL/agent getter, request
//! or send API. Construction cannot prove endpoint/owner/transport identity,
//! actual TLS handshake or authority. Future operation-specific transport
//! must bind the actual retained backend custody and use the bounded decoder.
use super::semantic_endpoint_contract::{
    parse_untrusted_embedding_response, parse_untrusted_qdrant_response, EndpointScheme,
    SemanticHttpOperation, SemanticHttpShapeError, UntrustedSemanticEndpoint,
    UntrustedSemanticHttpEnvelope,
};
use super::semantic_tls_contract::ConfiguredCaTlsContext;
use std::{
    io::Read,
    time::{Duration, Instant},
};

/// Selected trust shape only, never independent endpoint or CA custody.
/// A custom context is already roots-only and immutable.
pub enum SemanticAgentTrust<'a> {
    PlainHttpNoTls,
    DefaultHttpsTrust,
    ConfiguredCa(&'a ConfiguredCaTlsContext),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SemanticAgentError {
    TrustMismatch,
    InvalidTimeout,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TrustMode {
    PlainHttpNoTls,
    DefaultHttpsTrust,
    ConfiguredCa,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ConstructionPolicy {
    operation: SemanticHttpOperation,
    trust: TrustMode,
    https_only: bool,
    timeout: Duration,
    redirects: u32,
    use_implicit_proxy: bool,
    response_limit: usize,
}

fn policy(
    endpoint: &UntrustedSemanticEndpoint,
    trust: &SemanticAgentTrust<'_>,
) -> Result<ConstructionPolicy, SemanticAgentError> {
    let (mode, https_only) = match (endpoint.scheme(), trust) {
        (EndpointScheme::PlainHttp, SemanticAgentTrust::PlainHttpNoTls) => {
            (TrustMode::PlainHttpNoTls, false)
        }
        (EndpointScheme::Https, SemanticAgentTrust::DefaultHttpsTrust) => {
            (TrustMode::DefaultHttpsTrust, true)
        }
        (EndpointScheme::Https, SemanticAgentTrust::ConfiguredCa(_))
            if endpoint.operation() == SemanticHttpOperation::QdrantSearch =>
        {
            (TrustMode::ConfiguredCa, true)
        }
        _ => return Err(SemanticAgentError::TrustMismatch),
    };
    let timeout = Duration::from_secs(endpoint.timeout_seconds());
    if timeout.is_zero() || Instant::now().checked_add(timeout).is_none() {
        return Err(SemanticAgentError::InvalidTimeout);
    }
    let operation = endpoint.operation();
    Ok(ConstructionPolicy {
        operation,
        trust: mode,
        https_only,
        timeout,
        redirects: 0,
        use_implicit_proxy: false,
        response_limit: operation.response_limit(),
    })
}

trait AgentFactory {
    type Agent;
    fn build(&mut self, policy: ConstructionPolicy, trust: SemanticAgentTrust<'_>) -> Self::Agent;
}
struct PinnedUreqFactory;
impl AgentFactory for PinnedUreqFactory {
    type Agent = ureq::Agent;
    fn build(&mut self, policy: ConstructionPolicy, trust: SemanticAgentTrust<'_>) -> Self::Agent {
        // Existing pinned Ureq overall timeout does not override connect
        // timeout, so explicitly set all. Its DNS resolver cannot be
        // interrupted: this is not a claimed hard network deadline.
        let builder = ureq::AgentBuilder::new()
            .try_proxy_from_env(policy.use_implicit_proxy)
            .https_only(policy.https_only)
            .timeout_connect(policy.timeout)
            .timeout_read(policy.timeout)
            .timeout_write(policy.timeout)
            .timeout(policy.timeout)
            .redirects(policy.redirects)
            .redirect_auth_headers(ureq::RedirectAuthHeaders::Never);
        // Ureq default roots are effective only for DefaultHttpsTrust.
        // On configured CA explicitly replace with exact custom roots-only
        // context. Plain HTTP is non-TLS, never a TLS fallback.
        let builder = match trust {
            SemanticAgentTrust::ConfiguredCa(context) => context.apply_to_ureq_builder(builder),
            SemanticAgentTrust::DefaultHttpsTrust | SemanticAgentTrust::PlainHttpNoTls => builder,
        };
        // Build config/pool only. No request(), call(), send(), actual
        // DNS, proxy environment lookup, token attachment or handshake.
        builder.build()
    }
}

fn construct_with_factory<F: AgentFactory>(
    endpoint: &UntrustedSemanticEndpoint,
    trust: SemanticAgentTrust<'_>,
    factory: &mut F,
) -> Result<(ConstructionPolicy, F::Agent), SemanticAgentError> {
    let policy = policy(endpoint, &trust)?;
    let agent = factory.build(policy, trust);
    Ok((policy, agent))
}

/// Non-executable agent bound to one exact validated endpoint shape. The
/// address and Agent remain private with no getter, Clone or Debug. No
/// credential input; actual opaque backend custody must remain retained
/// by the future internal caller. This is not permission or handshake proof.
pub struct DormantSemanticHttpAgent<'endpoint> {
    endpoint: &'endpoint UntrustedSemanticEndpoint,
    policy: ConstructionPolicy,
    agent: ureq::Agent,
}

/// Construct a pinned agent without any network operation or public request
/// API. This is a source contract only; actual transport caller is absent.
pub fn construct_dormant_semantic_http_agent<'endpoint>(
    endpoint: &'endpoint UntrustedSemanticEndpoint,
    trust: SemanticAgentTrust<'_>,
) -> Result<DormantSemanticHttpAgent<'endpoint>, SemanticAgentError> {
    let (policy, agent) = construct_with_factory(endpoint, trust, &mut PinnedUreqFactory)?;
    Ok(DormantSemanticHttpAgent {
        endpoint,
        policy,
        agent,
    })
}

// The future internal transport must decode using the exact operation, not
// a caller-selected parser or an unbounded reader. A parsed envelope is
// untrusted response shape only, never actual provider/request receipt.
fn decode_operation(
    operation: SemanticHttpOperation,
    status: u16,
    reader: impl Read,
) -> Result<UntrustedSemanticHttpEnvelope, SemanticHttpShapeError> {
    match operation {
        SemanticHttpOperation::QdrantSearch => parse_untrusted_qdrant_response(status, reader),
        SemanticHttpOperation::Embedding => parse_untrusted_embedding_response(status, reader),
    }
}
impl DormantSemanticHttpAgent<'_> {
    pub(crate) fn decode_untrusted_response(
        &self,
        status: u16,
        reader: impl Read,
    ) -> Result<UntrustedSemanticHttpEnvelope, SemanticHttpShapeError> {
        decode_operation(self.policy.operation, status, reader)
    }
}

#[cfg(test)]
mod tests {
    use super::super::semantic_endpoint_contract::{embedding_endpoint, qdrant_search_endpoint};
    use super::super::semantic_tls_contract::configured_ca_tls_context;
    use super::*;
    use std::io::{self, Cursor};

    #[derive(Default)]
    struct FakeFactory {
        calls: Vec<ConstructionPolicy>,
    }
    impl AgentFactory for FakeFactory {
        type Agent = ();
        fn build(&mut self, policy: ConstructionPolicy, trust: SemanticAgentTrust<'_>) {
            assert!(matches!(
                (policy.trust, trust),
                (
                    TrustMode::PlainHttpNoTls,
                    SemanticAgentTrust::PlainHttpNoTls
                ) | (
                    TrustMode::DefaultHttpsTrust,
                    SemanticAgentTrust::DefaultHttpsTrust
                ) | (TrustMode::ConfiguredCa, SemanticAgentTrust::ConfiguredCa(_))
            ));
            self.calls.push(policy);
        }
    }

    #[test]
    fn exact_qdrant_policy_and_custom_roots_without_real_agent() {
        let endpoint = qdrant_search_endpoint("https://qdrant.fixture.invalid", "fixture").unwrap();
        let context = configured_ca_tls_context(include_bytes!(
            "../tests/fixtures/semantic_fictional_ca.pem"
        ))
        .unwrap();
        let mut factory = FakeFactory::default();
        let (policy, ()) = construct_with_factory(
            &endpoint,
            SemanticAgentTrust::ConfiguredCa(&context),
            &mut factory,
        )
        .unwrap();
        assert_eq!(policy.operation, SemanticHttpOperation::QdrantSearch);
        assert_eq!(policy.trust, TrustMode::ConfiguredCa);
        assert!(policy.https_only);
        assert_eq!(policy.timeout, Duration::from_secs(45));
        assert_eq!(policy.redirects, 0);
        assert!(!policy.use_implicit_proxy);
        assert_eq!(policy.response_limit, 8_000_000);
        assert_eq!(factory.calls, [policy]);
    }

    #[test]
    fn embedding_default_and_plain_http_never_use_custom_or_mismatched_trust() {
        let https = embedding_endpoint("https://embedding.fixture.invalid/v1", Some(17)).unwrap();
        let plain = embedding_endpoint("http://embedding.fixture.invalid", None).unwrap();
        let mut factory = FakeFactory::default();
        let (policy, ()) =
            construct_with_factory(&https, SemanticAgentTrust::DefaultHttpsTrust, &mut factory)
                .unwrap();
        assert_eq!(policy.operation, SemanticHttpOperation::Embedding);
        assert_eq!(policy.timeout, Duration::from_secs(17));
        assert_eq!(policy.response_limit, 32_000_000);
        let (plain_policy, ()) =
            construct_with_factory(&plain, SemanticAgentTrust::PlainHttpNoTls, &mut factory)
                .unwrap();
        assert!(!plain_policy.https_only);
        assert_eq!(plain_policy.timeout, Duration::from_secs(180));
        assert_eq!(
            construct_with_factory(&plain, SemanticAgentTrust::DefaultHttpsTrust, &mut factory)
                .err(),
            Some(SemanticAgentError::TrustMismatch)
        );
        assert_eq!(
            construct_with_factory(&https, SemanticAgentTrust::PlainHttpNoTls, &mut factory).err(),
            Some(SemanticAgentError::TrustMismatch)
        );
        let context = configured_ca_tls_context(include_bytes!(
            "../tests/fixtures/semantic_fictional_ca.pem"
        ))
        .unwrap();
        assert_eq!(
            construct_with_factory(
                &plain,
                SemanticAgentTrust::ConfiguredCa(&context),
                &mut factory
            )
            .err(),
            Some(SemanticAgentError::TrustMismatch)
        );
        assert_eq!(
            construct_with_factory(
                &https,
                SemanticAgentTrust::ConfiguredCa(&context),
                &mut factory
            )
            .err(),
            Some(SemanticAgentError::TrustMismatch)
        );
        assert_eq!(factory.calls.len(), 2);
    }

    #[test]
    fn operation_decoder_preserves_existing_status_and_bounded_reader() {
        assert_eq!(
            decode_operation(
                SemanticHttpOperation::QdrantSearch,
                404,
                Cursor::new(br#"{"status":"error"}"#)
            )
            .unwrap()
            .into_untrusted_parts()
            .0,
            404
        );
        assert_eq!(
            decode_operation(
                SemanticHttpOperation::Embedding,
                404,
                Cursor::new(b"unused")
            )
            .err(),
            Some(SemanticHttpShapeError::EmbeddingsHttp(404))
        );
        assert_eq!(
            decode_operation(
                SemanticHttpOperation::QdrantSearch,
                302,
                Cursor::new(b"unused")
            )
            .err(),
            Some(SemanticHttpShapeError::RedirectRefused)
        );
        // The shared endpoint parser has the large-reader sentinel tests;
        // the factory tests above verify the exact per-operation limits.
        struct NeverRead;
        impl Read for NeverRead {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                panic!("refused status must not consume body")
            }
        }
        assert_eq!(
            decode_operation(SemanticHttpOperation::Embedding, 503, NeverRead).err(),
            Some(SemanticHttpShapeError::EmbeddingsHttp(503))
        );
    }
}

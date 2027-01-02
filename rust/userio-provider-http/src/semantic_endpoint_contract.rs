//! Non-executable semantic provider HTTP shape and bounded response decoding.
//! Existing provider-http already pins url/ureq/serde_json; this module uses
//! only url and JSON parsing plus bounded Read. It does not create an agent,
//! select actual configuration, obtain credentials/CA custody, choose mesh
//! fallback, send a request, or prove that any response came from a provider.
//! The existing retained semantic request and real configuration/credential/
//! TLS/transport custody must eventually be composed by a trusted caller.
use serde_json::Value;
use std::io::Read;
use url::Url;

const QDRANT_RESPONSE_LIMIT: usize = 8_000_000;
const EMBEDDING_RESPONSE_LIMIT: usize = 32_000_000;
const QDRANT_SEARCH_TIMEOUT_SECONDS: u64 = 45;
const DEFAULT_EMBEDDING_TIMEOUT_SECONDS: u64 = 180;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SemanticHttpShapeError {
    InvalidEndpoint,
    RedirectRefused,
    QdrantHttp(u16),
    EmbeddingsHttp(u16),
    QdrantUnreachable,
    EmbeddingsUnreachable,
    QdrantResponseTooLarge,
    EmbeddingResponseTooLarge,
    InvalidQdrantResponse,
    InvalidEmbeddingResponse,
}

impl SemanticHttpShapeError {
    pub fn reason(self) -> String {
        match self {
            Self::InvalidEndpoint => "invalid semantic provider endpoint".into(),
            Self::RedirectRefused => "semantic provider redirect refused".into(),
            Self::QdrantHttp(code) => format!("qdrant http {code}"),
            Self::EmbeddingsHttp(code) => format!("embeddings http {code}"),
            Self::QdrantUnreachable => "qdrant unreachable".into(),
            Self::EmbeddingsUnreachable => "embeddings unreachable".into(),
            Self::QdrantResponseTooLarge => "qdrant response exceeds limit".into(),
            Self::EmbeddingResponseTooLarge => "embeddings response exceeds limit".into(),
            Self::InvalidQdrantResponse => "invalid qdrant response".into(),
            Self::InvalidEmbeddingResponse => "invalid embedding response".into(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EndpointScheme {
    PlainHttp,
    Https,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SemanticHttpOperation {
    QdrantSearch,
    Embedding,
}

impl SemanticHttpOperation {
    pub(crate) fn response_limit(self) -> usize {
        match self {
            Self::QdrantSearch => QDRANT_RESPONSE_LIMIT,
            Self::Embedding => EMBEDDING_RESPONSE_LIMIT,
        }
    }
}

/// Endpoint syntax only, never trusted origin/connection/TLS evidence. No
/// Debug/Display or public URL getter. Legacy supports HTTP and HTTPS; a future
/// actual provider transport must independently prove the selected host, TLS
/// trust (including optional configured CA) and credential policy before
/// sending, never forwarding a credential across redirects.
pub struct UntrustedSemanticEndpoint {
    exact_target: String,
    scheme: EndpointScheme,
    timeout_seconds: u64,
    operation: SemanticHttpOperation,
}

impl UntrustedSemanticEndpoint {
    pub fn scheme(&self) -> EndpointScheme {
        self.scheme
    }
    pub fn timeout_seconds(&self) -> u64 {
        self.timeout_seconds
    }
    pub(crate) fn operation(&self) -> SemanticHttpOperation {
        self.operation
    }
    /// Negative exact-target consistency check, not an endpoint getter or
    /// request permission. The private backend derives target from its own
    /// retained selected base and requires this fixed embedding operation.
    pub fn confirms_embedding_target(&self, target: &str) -> bool {
        self.operation == SemanticHttpOperation::Embedding && self.exact_target == target
    }
    /// Negative exact-target consistency check for the fixed Qdrant leg.
    /// No retained endpoint getter or executable permission.
    pub fn confirms_qdrant_target(&self, target: &str) -> bool {
        self.operation == SemanticHttpOperation::QdrantSearch && self.exact_target == target
    }
    // Reserved for a future actual trusted provider transport in this crate.
    // The value remains untrusted shape; no public operation is attached.
    pub(crate) fn exact_target(&self) -> &str {
        &self.exact_target
    }
}

fn python_strip(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
}

fn checked_endpoint(
    raw: String,
    timeout_seconds: u64,
    operation: SemanticHttpOperation,
) -> Result<UntrustedSemanticEndpoint, SemanticHttpShapeError> {
    use SemanticHttpShapeError::InvalidEndpoint;
    // Refuse ambiguous transformations, userinfo, query, fragment and
    // controls instead of approximating what a different HTTP parser sends.
    // Legacy selected setting is already stripped before suffix processing.
    if raw
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return Err(InvalidEndpoint);
    }
    let (scheme, remainder) = raw.split_once("://").ok_or(InvalidEndpoint)?;
    let scheme = match scheme {
        "http" => EndpointScheme::PlainHttp,
        "https" => EndpointScheme::Https,
        _ => return Err(InvalidEndpoint),
    };
    let (authority, path) = remainder.split_once('/').ok_or(InvalidEndpoint)?;
    if authority.is_empty() || authority.contains('@') {
        return Err(InvalidEndpoint);
    }
    let parsed = Url::parse(&raw).map_err(|_| InvalidEndpoint)?;
    if !parsed.has_host()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.path().strip_prefix('/') != Some(path)
    {
        return Err(InvalidEndpoint);
    }
    // Exact raw path equality excludes normalized dot-segments, implicit
    // escaping and ambiguous parser rewrites. Keep original target private.
    Ok(UntrustedSemanticEndpoint {
        exact_target: raw,
        scheme,
        timeout_seconds,
        operation,
    })
}

/// Exact ordinary Qdrant search suffix from the retained request contract.
/// No arbitrary path/method argument; the configured collection is merely
/// a syntactically checked single segment, not a namespace proof.
pub fn qdrant_search_endpoint(
    base: &str,
    collection: &str,
) -> Result<UntrustedSemanticEndpoint, SemanticHttpShapeError> {
    checked_endpoint(
        qdrant_search_target_text(base, collection)?,
        QDRANT_SEARCH_TIMEOUT_SECONDS,
        SemanticHttpOperation::QdrantSearch,
    )
}

/// Pure fixed target text from the caller's own supplied base/collection,
/// not a getter of any retained endpoint or request permission. The actual
/// retained caller independently checks the validated opaque endpoint.
pub fn qdrant_search_target_text(
    base: &str,
    collection: &str,
) -> Result<String, SemanticHttpShapeError> {
    let base = python_strip(base).trim_end_matches('/');
    if collection.is_empty()
        || matches!(collection, "." | "..")
        || !collection
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(SemanticHttpShapeError::InvalidEndpoint);
    }
    Ok(format!("{base}/collections/{collection}/points/search"))
}

/// Legacy resolve_settings integer fallback for already parsed selected
/// timeout. Invalid/absent/nonpositive selection uses 180 seconds. This is
/// not a deployment selector; no environment or actual configuration read.
pub fn embedding_timeout_seconds(selected: Option<i64>) -> u64 {
    selected
        .and_then(|v| u64::try_from(v).ok())
        .filter(|v| *v > 0)
        .unwrap_or(DEFAULT_EMBEDDING_TIMEOUT_SECONDS)
}

/// Exact ordinary OpenAI-compatible embedding suffix normalization: bare
/// origin, v1 base, full embeddings path. No mesh/credential selection.
pub fn embedding_endpoint(
    base: &str,
    selected_timeout: Option<i64>,
) -> Result<UntrustedSemanticEndpoint, SemanticHttpShapeError> {
    let target = userio_core::semantic_embedding_request::legacy_embedding_endpoint(base);
    checked_endpoint(
        target,
        embedding_timeout_seconds(selected_timeout),
        SemanticHttpOperation::Embedding,
    )
}

fn read_bounded(
    reader: impl Read,
    limit: usize,
    unreachable: SemanticHttpShapeError,
    too_large: SemanticHttpShapeError,
) -> Result<Vec<u8>, SemanticHttpShapeError> {
    let mut bytes = Vec::new();
    reader
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| unreachable)?;
    if bytes.len() > limit {
        return Err(too_large);
    }
    Ok(bytes)
}

/// Parsed bytes only, no response binding to an actual selected endpoint,
/// namespace, request, owner or verified transport. Neither status nor JSON
/// metadata is a real provider receipt or readiness/authorization.
pub struct UntrustedSemanticHttpEnvelope {
    status: u16,
    json: Value,
}
impl UntrustedSemanticHttpEnvelope {
    pub fn into_untrusted_parts(self) -> (u16, Value) {
        (self.status, self.json)
    }
}

/// Exact legacy generic Qdrant read statuses (200/201 and HTTP error 404)
/// and nonempty JSON object. The search-specific reducer still rejects
/// 201/404. Redirects fail closed, matching existing native provider clients.
pub fn parse_untrusted_qdrant_response(
    status: u16,
    reader: impl Read,
) -> Result<UntrustedSemanticHttpEnvelope, SemanticHttpShapeError> {
    use SemanticHttpShapeError::*;
    if (300..400).contains(&status) {
        return Err(RedirectRefused);
    }
    if !matches!(status, 200 | 201 | 404) {
        return Err(QdrantHttp(status));
    }
    let raw = read_bounded(
        reader,
        QDRANT_RESPONSE_LIMIT,
        QdrantUnreachable,
        QdrantResponseTooLarge,
    )?;
    // Normal provider JSON is UTF-8. Refuse alternate encodings rather than
    // silently transcoding potentially ambiguous response bytes.
    let json: Value = serde_json::from_slice(&raw).map_err(|_| InvalidQdrantResponse)?;
    if !json.as_object().is_some_and(|object| !object.is_empty()) {
        return Err(InvalidQdrantResponse);
    }
    Ok(UntrustedSemanticHttpEnvelope { status, json })
}

/// Legacy HTTP embedding branch only. Its response reader requests at most
/// 32,000,001 bytes but did not explicitly reject that sentinel; native
/// rejects over-limit/partial response rather than parsing a truncated value.
/// No pin/model/vector validation here: the existing core response contract
/// consumes untrusted JSON only after actual applicable transport custody.
pub fn parse_untrusted_embedding_response(
    status: u16,
    reader: impl Read,
) -> Result<UntrustedSemanticHttpEnvelope, SemanticHttpShapeError> {
    use SemanticHttpShapeError::*;
    if (300..400).contains(&status) {
        return Err(RedirectRefused);
    }
    if !(200..300).contains(&status) {
        return Err(EmbeddingsHttp(status));
    }
    let raw = read_bounded(
        reader,
        EMBEDDING_RESPONSE_LIMIT,
        EmbeddingsUnreachable,
        EmbeddingResponseTooLarge,
    )?;
    let json: Value = serde_json::from_slice(&raw).map_err(|_| EmbeddingsUnreachable)?;
    if !json.is_object() {
        return Err(InvalidEmbeddingResponse);
    }
    Ok(UntrustedSemanticHttpEnvelope { status, json })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{self, Cursor};

    #[test]
    fn exact_embedding_suffix_and_timeout_fallback() {
        for base in [
            " https://fixture.invalid ",
            "https://fixture.invalid/v1/",
            "https://fixture.invalid/v1/embeddings///",
        ] {
            let endpoint = embedding_endpoint(base, None).unwrap();
            assert_eq!(
                endpoint.exact_target(),
                "https://fixture.invalid/v1/embeddings"
            );
            assert_eq!(endpoint.scheme(), EndpointScheme::Https);
            assert_eq!(endpoint.timeout_seconds(), 180);
        }
        let endpoint = embedding_endpoint("http://fixture.invalid/prefix", Some(17)).unwrap();
        assert_eq!(
            endpoint.exact_target(),
            "http://fixture.invalid/prefix/v1/embeddings"
        );
        assert_eq!(endpoint.scheme(), EndpointScheme::PlainHttp);
        assert_eq!(endpoint.timeout_seconds(), 17);
        assert_eq!(embedding_timeout_seconds(Some(0)), 180);
        assert_eq!(embedding_timeout_seconds(Some(-1)), 180);
    }
    #[test]
    fn exact_qdrant_fixed_path_and_scheme_no_arbitrary_path() {
        let endpoint = qdrant_search_endpoint(
            "https://fixture.invalid:8443/prefix///",
            "fictional.collection-1",
        )
        .unwrap();
        assert_eq!(
            endpoint.exact_target(),
            "https://fixture.invalid:8443/prefix/collections/fictional.collection-1/points/search"
        );
        assert_eq!(endpoint.timeout_seconds(), 45);
        for collection in ["", "..", ".", "a/b", "a%2fb", "a?b", "a#b", "a b"] {
            assert_eq!(
                qdrant_search_endpoint("https://fixture.invalid", collection).err(),
                Some(SemanticHttpShapeError::InvalidEndpoint)
            );
        }
    }
    #[test]
    fn ambiguous_url_shape_refused_without_network() {
        for base in [
            "",
            "file:///tmp/fixture",
            "https:///",
            "https://u@fixture.invalid",
            "https://@fixture.invalid",
            "https://u:p@fixture.invalid",
            "https://fixture.invalid?other=x",
            "https://fixture.invalid#fragment",
            "https://fixture.invalid/a/../b",
            "https://fixture.invalid/%2e%2e/b",
            "https://fixture.invalid\\foo",
            "https://fixture.invalid/a b",
            "https://fixture.invalid/\nfoo",
        ] {
            assert_eq!(
                embedding_endpoint(base, None).err(),
                Some(SemanticHttpShapeError::InvalidEndpoint),
                "{base}"
            );
        }
    }
    struct NeverRead;
    impl Read for NeverRead {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            panic!("refused status must not consume body")
        }
    }
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("fictional read failure"))
        }
    }
    #[test]
    fn bounded_status_and_json_contract_never_reads_refused_status() {
        for status in [200, 201, 404] {
            let result =
                parse_untrusted_qdrant_response(status, Cursor::new(br#"{"status":"ok"}"#))
                    .unwrap();
            assert_eq!(
                result.into_untrusted_parts(),
                (status, json!({"status":"ok"}))
            );
        }
        assert_eq!(
            parse_untrusted_qdrant_response(302, NeverRead).err(),
            Some(SemanticHttpShapeError::RedirectRefused)
        );
        assert_eq!(
            parse_untrusted_qdrant_response(500, NeverRead).err(),
            Some(SemanticHttpShapeError::QdrantHttp(500))
        );
        assert_eq!(
            parse_untrusted_embedding_response(307, NeverRead).err(),
            Some(SemanticHttpShapeError::RedirectRefused)
        );
        assert_eq!(
            parse_untrusted_embedding_response(401, NeverRead).err(),
            Some(SemanticHttpShapeError::EmbeddingsHttp(401))
        );
        assert_eq!(
            parse_untrusted_qdrant_response(200, Broken).err(),
            Some(SemanticHttpShapeError::QdrantUnreachable)
        );
        assert_eq!(
            parse_untrusted_embedding_response(200, Broken).err(),
            Some(SemanticHttpShapeError::EmbeddingsUnreachable)
        );
        for raw in [b"{}".as_slice(), b"[]", b"null", b"not-json"] {
            assert_eq!(
                parse_untrusted_qdrant_response(200, Cursor::new(raw)).err(),
                Some(SemanticHttpShapeError::InvalidQdrantResponse)
            );
        }
        assert_eq!(
            parse_untrusted_embedding_response(200, Cursor::new(b"[]")).err(),
            Some(SemanticHttpShapeError::InvalidEmbeddingResponse)
        );
        assert_eq!(
            parse_untrusted_embedding_response(200, Cursor::new(b"broken")).err(),
            Some(SemanticHttpShapeError::EmbeddingsUnreachable)
        );
        assert_eq!(
            parse_untrusted_embedding_response(200, Cursor::new(br#"{"model":"fictional"}"#))
                .unwrap()
                .into_untrusted_parts(),
            (200, json!({"model":"fictional"}))
        );
    }
    #[test]
    fn exact_8mb_boundary_and_embedding_sentinel_without_oversized_read() {
        // Streaming fixture generates spaces only; the fixed take() cap
        // prevents consumption beyond limit+1 even if the source is endless.
        let small = Cursor::new(br#"{"status":"ok"}"#);
        let padding =
            io::repeat(b' ').take((QDRANT_RESPONSE_LIMIT - br#"{"status":"ok"}"#.len()) as u64);
        assert!(parse_untrusted_qdrant_response(200, small.chain(padding)).is_ok());
        assert_eq!(
            parse_untrusted_qdrant_response(200, io::repeat(b' ')).err(),
            Some(SemanticHttpShapeError::QdrantResponseTooLarge)
        );
        assert_eq!(
            parse_untrusted_embedding_response(200, io::repeat(b' ')).err(),
            Some(SemanticHttpShapeError::EmbeddingResponseTooLarge)
        );
    }
}

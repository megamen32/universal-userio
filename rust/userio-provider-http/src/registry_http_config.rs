//! Dormant generic registry HTTP constructor metadata, following legacy
//! HttpConnector.__init__ and fixed read/download limit policy. No actual
//! environment/config/file/token read, transport, public path or grant here.
//! The existing registry config plan and independent scoped producer remain
//! required. Endpoint and token-file reference are retained only privately,
//! never formatted, returned, logged, or treated as an opened credential.
use crate::http_endpoint_shape::valid_read_endpoint;
use serde_json::Value;
use url::Url;

const DEFAULT_HTTP_BYTES: u64 = 2 * 1024 * 1024;
const MAX_HTTP_BYTES: u64 = 20 * 1024 * 1024;
const MAX_HTTP_INDEX: u64 = 99;
const DEFAULT_TIMEOUT_SECONDS: u64 = 5;
const ORDINARY_RESPONSE_BYTES: u64 = 2_000_000;

pub(crate) struct OpaqueRegistryConfig<'a> {
    owner_ref: &'a str,
    account_ref: &'a str,
    entry_slot: usize,
    endpoint: &'a str,
    // Existing registry field set permits only a token_file, not inline token.
    token_file: &'a str,
    max_bytes: u64,
    max_index: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Evidence {
    Matching,
    Different,
    Unavailable,
}

pub(crate) struct ConfigFacts<'a> {
    pub input: &'a OpaqueRegistryConfig<'a>,
    pub owner: Evidence,
    pub account: Evidence,
    pub entry: Evidence,
    pub limits: Evidence,
}

/// No Debug or raw value getters. These are opaque unconsumed config
/// references; no file ownership, protection or token validity is asserted.
pub(crate) struct CheckedHttpConfig<'a> {
    _owner_ref: &'a str,
    _account_ref: &'a str,
    _entry_slot: usize,
    _base_endpoint: &'a str,
    _token_file: &'a str,
    max_bytes: u64,
    max_index: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ConfigError {
    ScopeRefused,
    ScopeUnavailable,
    InvalidEndpoint,
    MissingTokenFile,
    InvalidLimits,
    InvalidAttachmentIndex,
}

/// Reuse the native strict URL predicate. Raw explicit authority checking
/// refuses WHATWG-only ambiguous forms that urlsplit would not identify as
/// the same host, and preserves the exact ordinary rstrip('/') path base.
fn endpoint_shape(raw: &str) -> Result<&str, ConfigError> {
    let (scheme, rest) = raw.split_once("://").ok_or(ConfigError::InvalidEndpoint)?;
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
        || raw.contains('\\')
    {
        return Err(ConfigError::InvalidEndpoint);
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return Err(ConfigError::InvalidEndpoint);
    }
    let parsed = Url::parse(raw).map_err(|_| ConfigError::InvalidEndpoint)?;
    if !valid_read_endpoint(&parsed) {
        return Err(ConfigError::InvalidEndpoint);
    }
    Ok(raw.trim_end_matches('/'))
}

pub(crate) fn check<'a>(
    input: &'a OpaqueRegistryConfig<'a>,
    facts: &ConfigFacts<'a>,
) -> Result<CheckedHttpConfig<'a>, ConfigError> {
    if !std::ptr::eq(input, facts.input)
        || input.owner_ref.is_empty()
        || input.account_ref.is_empty()
    {
        return Err(ConfigError::ScopeRefused);
    }
    let proof = [facts.owner, facts.account, facts.entry, facts.limits];
    if proof.contains(&Evidence::Different) {
        return Err(ConfigError::ScopeRefused);
    }
    if proof.contains(&Evidence::Unavailable) {
        return Err(ConfigError::ScopeUnavailable);
    }
    let base_endpoint = endpoint_shape(input.endpoint)?;
    // Exact file-only constructor branch: nonempty reference, no path opening,
    // canonicalization, or guessing protected-file status. Inline token absent.
    if input.token_file.is_empty() {
        return Err(ConfigError::MissingTokenFile);
    }
    // Same exact legacy policy bounds rechecked before a limit is observed.
    if !(1..=MAX_HTTP_BYTES).contains(&input.max_bytes) || input.max_index > MAX_HTTP_INDEX {
        return Err(ConfigError::InvalidLimits);
    }
    Ok(CheckedHttpConfig {
        _owner_ref: input.owner_ref,
        _account_ref: input.account_ref,
        _entry_slot: input.entry_slot,
        _base_endpoint: base_endpoint,
        _token_file: input.token_file,
        max_bytes: input.max_bytes,
        max_index: input.max_index,
    })
}

pub(crate) enum FixedRead<'a> {
    Capabilities,
    HistoryPage,
    Download { attachment_index: &'a Value },
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ReadShape {
    pub path: &'static str,
    pub operation: Option<&'static str>,
    pub timeout_seconds: u64,
    pub response_bytes: u64,
    pub download_max_bytes: Option<u64>,
    pub attachment_index: Option<u64>,
}

impl CheckedHttpConfig<'_> {
    /// Metadata for fixed existing read operations only, not a request path
    /// override, capability grant or transport. Legacy download response cap:
    /// base64 expansion plus 65536, ordinary JSON response 2,000,000 bytes.
    pub(crate) fn read_shape(&self, operation: FixedRead<'_>) -> Result<ReadShape, ConfigError> {
        let (path, operation, response_bytes, download_max_bytes, attachment_index) =
            match operation {
                FixedRead::Capabilities => (
                    "/v1/capabilities",
                    None,
                    ORDINARY_RESPONSE_BYTES,
                    None,
                    None,
                ),
                FixedRead::HistoryPage => (
                    "/v1/execute",
                    Some("history_page"),
                    ORDINARY_RESPONSE_BYTES,
                    None,
                    None,
                ),
                FixedRead::Download { attachment_index } => {
                    let index = attachment_index
                        .as_u64()
                        .filter(|v| *v <= self.max_index)
                        .ok_or(ConfigError::InvalidAttachmentIndex)?;
                    let cap = 4 * ((self.max_bytes + 2) / 3) + 65_536;
                    (
                        "/v1/execute",
                        Some("download"),
                        cap,
                        Some(self.max_bytes),
                        Some(index),
                    )
                }
            };
        Ok(ReadShape {
            path,
            operation,
            response_bytes,
            download_max_bytes,
            attachment_index,
            timeout_seconds: DEFAULT_TIMEOUT_SECONDS,
        })
    }
}

#[path = "registry_http_process_source.rs"]
mod process_source;

#[cfg(test)]
#[path = "registry_http_config_tests.rs"]
mod tests;

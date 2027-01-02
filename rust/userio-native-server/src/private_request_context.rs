//! Source-only bounded observations of the actual tiny_http parsed request.
//! Parser-observed text and header occurrences are not original wire bytes,
//! authenticated identity or permission. No logging, copying credential
//! values, network access, route activation or public request constructor.
use tiny_http::{Header, Request};
use userio_native_server::local_host;

// The legacy HTTP parser bounds a request/header line at 65536 bytes and
// accepts at most 100 header fields. These conservative bounds apply to
// retained parsed strings; they do not certify the original wire encoding.
const MAX_PARSED_LINE_BYTES: usize = 65_536;
const MAX_HEADER_OCCURRENCES: usize = 100;

#[derive(Debug, Eq, PartialEq)]
pub(super) enum LocalRequestCaptureError {
    NotLocal,
    TooManyHeaders,
    ParsedLineTooLong,
}

/// Borrow only the actual parser's request fields; never synthesize identity
/// or merge, decode, sort, trim, lowercase or drop a header occurrence.
/// No Debug or serialization implementation for any observed values.
pub(super) struct LocalRequestContext<'a> {
    method: &'a str,
    raw_target: &'a str,
    headers: &'a [Header],
}

impl LocalRequestContext<'_> {
    pub(super) fn method(&self) -> &str {
        self.method
    }

    pub(super) fn raw_target(&self) -> &str {
        self.raw_target
    }

    pub(super) fn header_pairs(&self) -> impl Iterator<Item = (&str, &str)> + '_ {
        self.headers
            .iter()
            .map(|header| (header.field.as_str().as_str(), header.value.as_str()))
    }
}

/// Fixed source boundary for a future private receiver only. The existing
/// default native-server listener does not invoke this function or gain any
/// route. Local peer and exact single Host are necessary transport facts,
/// never a caller identity, authentication or admission.
pub(super) fn capture_local_request<'a>(
    request: &'a Request,
    expected_host: &str,
) -> Result<LocalRequestContext<'a>, LocalRequestCaptureError> {
    if !request
        .remote_addr()
        .is_some_and(|peer| peer.ip().is_loopback())
    {
        return Err(LocalRequestCaptureError::NotLocal);
    }
    let headers = request.headers();
    if headers.len() > MAX_HEADER_OCCURRENCES {
        return Err(LocalRequestCaptureError::TooManyHeaders);
    }
    let hosts: Vec<_> = headers
        .iter()
        .filter(|header| header.field.equiv("Host"))
        .map(|header| header.value.as_str())
        .collect();
    if !local_host(&hosts, expected_host) {
        return Err(LocalRequestCaptureError::NotLocal);
    }
    let method = request.method().as_str();
    let raw_target = request.url();
    // Bound parsed method+target with minimum separators, and each parsed
    // field/value with colon/space/CRLF. Do not reconstruct a wire request.
    if method
        .len()
        .saturating_add(raw_target.len())
        .saturating_add(4)
        > MAX_PARSED_LINE_BYTES
        || headers.iter().any(|header| {
            header
                .field
                .as_str()
                .as_str()
                .len()
                .saturating_add(header.value.as_str().len())
                .saturating_add(4)
                > MAX_PARSED_LINE_BYTES
        })
    {
        return Err(LocalRequestCaptureError::ParsedLineTooLong);
    }
    Ok(LocalRequestContext {
        method,
        raw_target,
        headers,
    })
}

#[cfg(test)]
#[path = "private_request_context_tests.rs"]
mod tests;

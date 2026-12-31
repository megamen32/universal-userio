//! Feature-gated transport bridge for only the explicit finite-route
//! configured metadata proof. No public owner, credential or grant constructor.
use super::{
    combined_selection::{
        combined_runtime::PrivateCombinedReadRuntime, select_current_process_read_and_auth_startup,
    },
    trusted_composition::{configured_metadata_target_supported, NativeReadReply},
};
use serde_json::json;
use std::net::TcpStream;

#[path = "raw_http_head.rs"]
pub(super) mod raw_http_head;
use raw_http_head::{receive_configured_raw_request, RawHeadError, RawRequestHead};

/// Opaque deployment-selected readonly/auth owner. Construct only through
/// the existing process selection and readonly opener, never request inputs.
pub struct NativeConfiguredMetadataTransport {
    runtime: PrivateCombinedReadRuntime,
}

/// Exact single-use actual raw TCP request observation, bound to the same
/// retained transport. Header values are private, never logged or exported.
pub struct NativeConfiguredRequest<'a> {
    transport: &'a NativeConfiguredMetadataTransport,
    head: RawRequestHead,
}

impl NativeConfiguredRequest<'_> {
    pub fn method(&self) -> &str {
        self.head.method()
    }

    pub fn raw_target(&self) -> &str {
        self.head.raw_target()
    }
}

pub(super) fn receive_refusal(error: RawHeadError) -> NativeReadReply {
    match error {
        RawHeadError::NotLocal => NativeReadReply {
            status: 400,
            body: json!({"error":"local_request_required"}),
        },
        RawHeadError::AmbiguousAuthorization => NativeReadReply {
            status: 503,
            body: json!({"error":"read service unavailable"}),
        },
        RawHeadError::UnsupportedBody => NativeReadReply {
            status: 403,
            body: json!({"error":"forbidden"}),
        },
        RawHeadError::Deadline => NativeReadReply {
            status: 408,
            body: json!({"error":"request_timeout"}),
        },
        _ => NativeReadReply {
            status: 400,
            body: json!({"error":"request_not_supported"}),
        },
    }
}

impl NativeConfiguredMetadataTransport {
    /// Explicit source mode only. No fallback to a different store/policy,
    /// no release/owner identity or dependency readiness inference.
    pub fn from_current_process() -> Result<Self, &'static str> {
        let selection = select_current_process_read_and_auth_startup()
            .map_err(|_| "configured_metadata_unavailable")?;
        let runtime = selection
            .open_combined_read_runtime()
            .map_err(|_| "configured_metadata_unavailable")?;
        Ok(Self { runtime })
    }

    /// The actual stream supplies local and remote addresses and exact raw
    /// HTTP bytes. No caller assertion or already-trimmed parser credentials.
    /// Caller must close this stream after the one response.
    pub fn receive_request<'a>(
        &'a self,
        stream: &mut TcpStream,
    ) -> Result<NativeConfiguredRequest<'a>, NativeReadReply> {
        let head = receive_configured_raw_request(stream).map_err(receive_refusal)?;
        Ok(NativeConfiguredRequest {
            transport: self,
            head,
        })
    }

    /// Source-only ordinary no-Origin primary MCP receiver. This is separate
    /// from configured metadata GET and is not registered by the listener.
    /// No public origin, proxy admission, service-account conversion or
    /// handler advertisement follows from this finite private subset.
    pub(super) fn serve_primary_mcp_stream(&self, stream: &mut TcpStream) -> NativeReadReply {
        let (runtime, policy) = self.runtime.retained_pair();
        runtime.serve_private_primary_mcp_stream(policy, stream)
    }

    /// Consume that exact observation once. Only the explicit finite closed
    /// route set uses the existing positive credential verification and
    /// admission/serve. Unsupported raw targets return None for the existing
    /// probe/404/405 policy; no alternate route or inferred permission.
    pub fn serve_received(&self, request: NativeConfiguredRequest<'_>) -> Option<NativeReadReply> {
        if !std::ptr::eq(self, request.transport) {
            return Some(NativeReadReply {
                status: 403,
                body: json!({"error":"forbidden"}),
            });
        }
        if !configured_metadata_target_supported(request.head.raw_target()) {
            return None;
        }
        let headers: Vec<_> = request.head.header_pairs().collect();
        Some(self.runtime.serve_private_configured_request(
            request.head.method(),
            request.head.raw_target(),
            &headers,
        ))
    }
}

#[cfg(test)]
#[path = "native_raw_configured_transport_tests.rs"]
mod tests;

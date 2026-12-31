//! Feature-gated transport for the existing finite configured metadata
//! reads and exact pending no-Origin primary MCP subset, no public grant.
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
// A single raw read selects one private parser policy.
use raw_http_head::{
    receive_configured_raw_request, receive_dispatch_raw, RawDispatch, RawHeadError, RawRequestHead,
};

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

/// Opaque one-read request from the explicit raw listener. Its primary
/// variant owns the pending body on the same socket; callers cannot mint
/// one from a method, path, headers, body or declared principal.
pub struct NativeConfiguredDispatchRequest<'transport, 'stream> {
    transport: &'transport NativeConfiguredMetadataTransport,
    request: RawDispatch<'stream>,
}

impl NativeConfiguredDispatchRequest<'_, '_> {
    pub fn method(&self) -> &str {
        match &self.request {
            RawDispatch::Metadata(head) => head.method(),
            RawDispatch::Primary(pending) => pending.head().method(),
        }
    }

    pub fn raw_target(&self) -> &str {
        match &self.request {
            RawDispatch::Metadata(head) => head.raw_target(),
            RawDispatch::Primary(pending) => pending.head().raw_target(),
        }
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

    /// One actual socket head; exact primary POST retains pending body,
    /// all other paths retain existing bodyless metadata policy.
    pub fn receive_dispatch_request<'transport, 'stream>(
        &'transport self,
        stream: &'stream mut TcpStream,
    ) -> Result<NativeConfiguredDispatchRequest<'transport, 'stream>, NativeReadReply> {
        let request = receive_dispatch_raw(stream).map_err(receive_refusal)?;
        Ok(NativeConfiguredDispatchRequest {
            transport: self,
            request,
        })
    }

    /// Consume the one opaque bodyless context request and return exact
    /// ordered bytes from its verified same-owner snapshot. Other paths or a
    /// receipt from another runtime cannot use this transport effect.
    pub fn serve_context_wire_received(
        &self,
        request: NativeConfiguredDispatchRequest<'_, '_>,
    ) -> Result<Vec<u8>, NativeReadReply> {
        let forbidden = || NativeReadReply {
            status: 403,
            body: json!({"error":"forbidden"}),
        };
        if !std::ptr::eq(self, request.transport) {
            return Err(forbidden());
        }
        let RawDispatch::Metadata(head) = request.request else {
            return Err(forbidden());
        };
        if head.method() != "GET" || head.raw_target() != "/v1/preferences/context" {
            return Err(forbidden());
        }
        let headers: Vec<_> = head.header_pairs().collect();
        self.runtime.serve_private_configured_context_wire(
            head.method(),
            head.raw_target(),
            &headers,
        )
    }

    /// Consume that same opaque request once. An exact primary request
    /// always receives the private admission outcome (including refusal),
    /// never falls back to another method/principal/route. Bodyless requests
    /// delegate to the unchanged configured metadata dispatch.
    pub fn serve_dispatch_received(
        &self,
        request: NativeConfiguredDispatchRequest<'_, '_>,
    ) -> Option<NativeReadReply> {
        if !std::ptr::eq(self, request.transport) {
            return Some(NativeReadReply {
                status: 403,
                body: json!({"error":"forbidden"}),
            });
        }
        match request.request {
            RawDispatch::Metadata(head) => self.serve_received(NativeConfiguredRequest {
                transport: request.transport,
                head,
            }),
            RawDispatch::Primary(pending) => {
                let (runtime, policy) = self.runtime.retained_pair();
                Some(runtime.serve_private_primary_mcp_pending(policy, pending))
            }
        }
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

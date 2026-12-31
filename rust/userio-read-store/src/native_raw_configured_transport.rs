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
#[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
#[path="native_raw_password_login.rs"]
mod password_login;
#[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
#[path="native_raw_web_session.rs"]
mod web_session_login;
#[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
#[path="native_raw_frontend.rs"]
mod frontend;
#[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
#[path="native_raw_self_principal.rs"]
mod self_principal;
#[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
#[path="native_raw_workspace_claim.rs"]
mod workspace_claim;
use raw_http_head::{
    receive_configured_raw_request, receive_dispatch_raw, RawDispatch, RawHeadError, RawRequestHead,
};

/// Opaque ordinary read transport or explicitly selected protected restored
/// stage with actual committed writer. Never constructed from request inputs.
pub struct NativeConfiguredMetadataTransport {
    runtime: TransportRuntime,
}
/// Exact one-response browser session result. No Debug: the redirect cookie
/// carries the newly issued authenticated session credential.
pub enum NativeWebSessionReply {
    Redirect { location:String, cookie:Option<String> },
    Html(Vec<u8>),
    Static { content_type: &'static str, body: Vec<u8> },
    InvalidHtml(Vec<u8>),
    Json(NativeReadReply),
}

enum TransportRuntime {
    Read(PrivateCombinedReadRuntime),
    #[cfg(all(
        target_os = "linux",
        target_pointer_width = "64",
        any(target_env = "gnu", target_env = "musl"),
        feature = "audited-writer-sqlite"
    ))]
    Staged {
        primary: std::cell::RefCell<super::trusted_composition::ActivatedPrimaryStage>,
        policy: crate::auth_startup_config::SelectedAuthStartup,
    },
}

impl TransportRuntime {
    fn read(&self) -> Option<&PrivateCombinedReadRuntime> {
        match self {
            Self::Read(runtime) => Some(runtime),
            #[cfg(all(
                target_os = "linux",
                target_pointer_width = "64",
                any(target_env = "gnu", target_env = "musl"),
                feature = "audited-writer-sqlite"
            ))]
            Self::Staged { .. } => None,
        }
    }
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
            RawDispatch::Primary(pending) | RawDispatch::PasswordLogin(pending) | RawDispatch::WebSessionLogin(pending) | RawDispatch::WorkspaceClaim(pending) => pending.head().method(),
        }
    }

    pub fn raw_target(&self) -> &str {
        match &self.request {
            RawDispatch::Metadata(head) => head.raw_target(),
            RawDispatch::Primary(pending) | RawDispatch::PasswordLogin(pending) | RawDispatch::WebSessionLogin(pending) | RawDispatch::WorkspaceClaim(pending) => pending.head().raw_target(),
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
        Ok(Self {
            runtime: TransportRuntime::Read(runtime),
        })
    }

    #[cfg(all(
        target_os = "linux",
        target_pointer_width = "64",
        any(target_env = "gnu", target_env = "musl"),
        feature = "audited-writer-sqlite"
    ))]
    /// Operator-selected new restored stage only. No configured live DB path
    /// or deployment writer publisher is consulted by this constructor.
    pub fn from_restored_stage(
        backup: &std::path::Path,
        expected_digest: &str,
        stage_directory: &std::path::Path,
        evidence_directory: &std::path::Path,
        intent_digest: &str,
    ) -> Result<Self, &'static str> {
        let policy = crate::auth_startup_config::select_current_process_auth_startup()
            .map_err(|_| "staged auth unavailable")?;
        if policy.empty_inbound_registration_witness().is_none() {
            return Err("staged inbound registration unavailable");
        }
        let primary = super::trusted_composition::activate_restored_writer_stage(
            backup,
            expected_digest,
            stage_directory,
            evidence_directory,
            intent_digest,
        )?;
        Ok(Self {
            runtime: TransportRuntime::Staged {
                primary: std::cell::RefCell::new(primary),
                policy,
            },
        })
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
        #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
        if let TransportRuntime::Staged {primary,policy}=&self.runtime {
            let unavailable=||NativeReadReply{status:503,body:json!({"error":"read service unavailable"})};
            let stage=primary.try_borrow().map_err(|_|unavailable())?;
            return stage.with_read_runtime(|runtime|runtime.serve_stage_raw_context(policy,head.method(),head.raw_target(),&headers))
                .map_err(|_|unavailable())?;
        }
        let Some(runtime) = self.runtime.read() else {
            return Err(forbidden());
        };
        runtime.serve_private_configured_context_wire(head.method(), head.raw_target(), &headers)
    }

    /// Consume that same opaque request once. An exact primary request
    /// always receives the private admission outcome (including refusal),
    /// never falls back to another method/principal/route. Bodyless requests
    /// delegate to the unchanged configured metadata dispatch.
    pub fn serve_web_session_received(&self,request:NativeConfiguredDispatchRequest<'_, '_>)->NativeWebSessionReply {
        let unavailable=|| NativeWebSessionReply::Json(NativeReadReply{status:503,body:json!({"error":"login service unavailable"})});
        if !std::ptr::eq(self,request.transport) {
            return NativeWebSessionReply::Json(NativeReadReply{status:403,body:json!({"error":"forbidden"})});
        }
        let RawDispatch::WebSessionLogin(pending)=request.request else {return unavailable();};
        match &self.runtime {
            TransportRuntime::Read(_)=>unavailable(),
            #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
            TransportRuntime::Staged{primary,..}=>match primary.try_borrow_mut() {
                Ok(mut stage)=>stage.with_primary(|store,writer|web_session_login::serve_web_session(pending,store,writer)).unwrap_or_else(|_|unavailable()),
                Err(_)=>unavailable(),
            },
        }
    }

    pub fn serve_web_lifecycle_received(&self,request:NativeConfiguredDispatchRequest<'_, '_>)->NativeWebSessionReply {
        let unavailable=|| NativeWebSessionReply::Json(NativeReadReply{status:503,body:json!({"error":"login service unavailable"})});
        if !std::ptr::eq(self,request.transport) {
            return NativeWebSessionReply::Json(NativeReadReply{status:403,body:json!({"error":"forbidden"})});
        }
        let RawDispatch::Metadata(head)=request.request else {return unavailable();};
        match &self.runtime {
            TransportRuntime::Read(_)=>NativeWebSessionReply::Json(if head.method()=="GET" {NativeReadReply{status:404,body:json!({"error":"route_not_available"})}} else {NativeReadReply{status:405,body:json!({"error":"method_not_allowed"})}}),
            #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
            TransportRuntime::Staged{primary,policy}=>match primary.try_borrow_mut() {
                Ok(mut stage)=>stage.with_primary(|store,_|web_session_login::serve_web_lifecycle(&head,policy,store)).unwrap_or_else(|_|unavailable()),
                Err(_)=>unavailable(),
            },
        }
    }

    pub fn serve_frontend_received(&self,request:NativeConfiguredDispatchRequest<'_, '_>)->NativeWebSessionReply {
        let unavailable=|| NativeWebSessionReply::Json(NativeReadReply{status:503,body:json!({"error":"frontend service unavailable"})});
        if !std::ptr::eq(self,request.transport) {
            return NativeWebSessionReply::Json(NativeReadReply{status:403,body:json!({"error":"forbidden"})});
        }
        let RawDispatch::Metadata(head)=request.request else {return unavailable();};
        match &self.runtime {
            TransportRuntime::Read(_)=>NativeWebSessionReply::Json(NativeReadReply{status:404,body:json!({"error":"route_not_available"})}),
            #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
            TransportRuntime::Staged{primary,policy}=>match primary.try_borrow_mut() {
                Ok(mut stage)=>stage.with_primary(|store,_|frontend::serve_frontend(&head,policy,store)).unwrap_or_else(|_|unavailable()),
                Err(_)=>unavailable(),
            },
        }
    }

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
            RawDispatch::WebSessionLogin(_) => Some(NativeReadReply{status:503,body:json!({"error":"web session response required"})}),
            RawDispatch::PasswordLogin(pending) => Some(match &self.runtime {
                TransportRuntime::Read(_) => NativeReadReply {status:503,body:json!({"error":"login service unavailable"})},
                #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
                TransportRuntime::Staged {primary,..} => match primary.try_borrow_mut() {
                    Ok(mut stage) => stage.with_primary(|store,writer|password_login::serve_password_login(pending,store,writer))
                        .unwrap_or_else(|_|NativeReadReply {status:503,body:json!({"error":"login service unavailable"})}),
                    Err(_)=>NativeReadReply {status:503,body:json!({"error":"login service unavailable"})},
                },
            }),
            RawDispatch::WorkspaceClaim(pending) => Some(match &self.runtime {
                TransportRuntime::Read(_) => NativeReadReply{status:503,body:json!({"error":"workspace claim writer unavailable"})},
                #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
                TransportRuntime::Staged{primary,policy}=>match primary.try_borrow_mut(){
                    Ok(mut stage)=>stage.with_primary(|store,writer|workspace_claim::serve_workspace_claim(pending,store,writer,policy))
                        .unwrap_or_else(|_|NativeReadReply{status:503,body:json!({"error":"workspace claim writer unavailable"})}),
                    Err(_)=>NativeReadReply{status:503,body:json!({"error":"workspace claim writer unavailable"})},
                },
            }),
            RawDispatch::Primary(pending) => Some(match &self.runtime {
                TransportRuntime::Read(runtime) => {
                    let (runtime, policy) = runtime.retained_pair();
                    runtime.serve_private_primary_mcp_pending(policy, pending)
                }
                #[cfg(all(
                    target_os = "linux",
                    target_pointer_width = "64",
                    any(target_env = "gnu", target_env = "musl"),
                    feature = "audited-writer-sqlite"
                ))]
                TransportRuntime::Staged { primary, policy } => match primary.try_borrow_mut() {
                    Ok(mut writer) => super::trusted_composition::serve_staged_primary_pending(
                        &mut writer,
                        policy,
                        pending,
                    ),
                    Err(_) => NativeReadReply {
                        status: 503,
                        body: json!({"error":"primary MCP writer unavailable"}),
                    },
                },
            }),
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
        #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
        if let TransportRuntime::Staged {primary,policy} = &self.runtime {
            if request.head.method()=="GET" && request.head.raw_target()=="/v1/connection-principal" {
                let refused=||NativeReadReply{status:503,body:json!({"error":"read service unavailable"})};
                return Some(match primary.try_borrow_mut() {
                    Ok(mut stage)=>stage.with_primary(|store,_|self_principal::serve_self_principal(store,policy,&headers))
                        .unwrap_or_else(|_|refused()),
                    Err(_)=>refused(),
                });
            }
            let unavailable=||NativeReadReply{status:503,body:json!({"error":"read service unavailable"})};
            return Some(match primary.try_borrow() {
                Ok(stage)=>stage.with_read_runtime(|runtime|runtime.serve_stage_raw_request(policy,request.head.method(),request.head.raw_target(),&headers))
                    .unwrap_or_else(|_|unavailable()),
                Err(_)=>unavailable(),
            });
        }
        let Some(runtime) = self.runtime.read() else {
            return None;
        };
        Some(runtime.serve_private_configured_request(
            request.head.method(),
            request.head.raw_target(),
            &headers,
        ))
    }
}

#[cfg(test)]
#[path = "native_raw_configured_transport_tests.rs"]
mod tests;

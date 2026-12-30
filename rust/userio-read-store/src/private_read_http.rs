//! Internal composition only: the existing authority adapter must supply the
//! original authenticated request decision. No credential processing, listener,
//! default identity, or fallback to a different implementation here.

use crate::{
    owner_read_router::{
        route_owner_get, ConversationListEffects, OwnerGetAdmission, OwnerGetReply,
    },
    phone_history_handler::PhoneHistoryEffects,
    read_startup_dependencies::OpenedReadDependencies,
    runtime_identity::{route_runtime_get, RuntimeIdentity, RuntimeMetadataAdmission},
    ReadStore,
};
use serde_json::json;

#[path = "private_context_route.rs"]
mod private_context_route;

/// A transport-provided split target. Path is still the exact encoded path;
/// query pairs are decoded once by the caller, preserving order and duplicates
/// (including empty values). Never infer admission from the supplied data.
pub(crate) struct CanonicalReadRequest<'a> {
    method: &'a str,
    path: &'a str,
    decoded_query: &'a [(&'a str, &'a str)],
}

impl<'a> CanonicalReadRequest<'a> {
    pub(crate) fn from_parts(
        method: &'a str,
        path: &'a str,
        decoded_query: &'a [(&'a str, &'a str)],
    ) -> Result<Self, &'static str> {
        if !path.starts_with('/')
            || path.starts_with("//")
            || path
                .bytes()
                .any(|b| b.is_ascii_control() || matches!(b, b' ' | b'?' | b'#'))
        {
            return Err("invalid canonical path");
        }
        Ok(Self {
            method,
            path,
            decoded_query,
        })
    }
}

/// All actual store/enrichment dependencies must be supplied, not fabricated
/// using empty results or a default owner. The metadata route does not need
/// this bundle, but still requires the same trusted authority adapter.
pub(crate) struct OwnerRouteDependencies<'d, L, P> {
    pub(crate) store: &'d ReadStore,
    pub(crate) list: &'d L,
    pub(crate) phone: &'d P,
}

fn error(status: u16, reason: &str) -> OwnerGetReply {
    OwnerGetReply::Handled {
        status,
        body: json!({"error":reason}),
    }
}

/// This private entry point never returns an unhandled result to a caller:
/// unimplemented routes are explicitly refused, not forwarded. Admission is
/// performed by the unchanged route-specific authority methods in the existing
/// routers, before their read effects. A missing adapter refuses the request.
pub(crate) fn serve_private_read<'a, A, L, P>(
    request: CanonicalReadRequest<'_>,
    admission: Option<&A>,
    owner_dependencies: Option<OwnerRouteDependencies<'_, L, P>>,
    identity: Option<&RuntimeIdentity>,
) -> OwnerGetReply
where
    A: OwnerGetAdmission<'a> + RuntimeMetadataAdmission,
    L: ConversationListEffects,
    P: PhoneHistoryEffects,
{
    serve_private_read_with_context(request, admission, owner_dependencies, identity, None)
}

/// Keep context dependencies separate from unrelated list/phone effects. The
/// trusted startup bundle binds the same read store and immutable public labels.
pub(crate) fn serve_private_read_with_context<'a, A, L, P>(
    request: CanonicalReadRequest<'_>,
    admission: Option<&A>,
    owner_dependencies: Option<OwnerRouteDependencies<'_, L, P>>,
    identity: Option<&RuntimeIdentity>,
    context: Option<&OpenedReadDependencies>,
) -> OwnerGetReply
where
    A: OwnerGetAdmission<'a> + RuntimeMetadataAdmission,
    L: ConversationListEffects,
    P: PhoneHistoryEffects,
{
    if request.method != "GET" {
        return error(405, "method not allowed");
    }
    let Some(admission) = admission else {
        return error(503, "read service unavailable");
    };
    let reply = if request.path == "/v1/runtime" {
        let Some(identity) = identity else {
            return error(503, "read service unavailable");
        };
        route_runtime_get(admission, identity, request.method, request.path)
    } else if request.path == "/v1/preferences/context" {
        private_context_route::route_context_get(admission, context, request.decoded_query)
    } else {
        let Some(dependencies) = owner_dependencies else {
            return error(503, "read service unavailable");
        };
        route_owner_get(
            dependencies.store,
            admission,
            dependencies.list,
            dependencies.phone,
            request.method,
            request.path,
            request.decoded_query,
        )
    };
    match reply {
        OwnerGetReply::Unhandled => error(404, "route not available"),
        handled => handled,
    }
}

/// Exact context-only wire projection through the same canonical route gate
/// and same opened dependencies. No generic reply serialization or fallback.
pub(crate) fn serve_private_context_wire<'a, A: OwnerGetAdmission<'a>>(
    request: CanonicalReadRequest<'_>,
    admission: &A,
    context: Option<&OpenedReadDependencies>,
) -> Result<Vec<u8>, OwnerGetReply> {
    if request.method != "GET" || request.path != "/v1/preferences/context" {
        return Err(error(403, "forbidden"));
    }
    private_context_route::route_context_wire(admission, context, request.decoded_query)
}

#[cfg(test)]
#[path = "private_read_http_tests.rs"]
mod tests;

//! Private display-only context preference GET. The same opened read
//! dependency supplies store and immutable public model labels. No environment,
//! credential parsing, model operation, authority construction or listener.
use crate::{
    owner_read_router::{OwnerGetAdmission, OwnerGetReply},
    owner_read_service::OwnerReadError,
    read_startup_dependencies::OpenedReadDependencies,
};
use serde_json::json;

fn error(status: u16, reason: &str) -> OwnerGetReply {
    OwnerGetReply::Handled {
        status,
        body: json!({"error":reason}),
    }
}

pub(super) fn route_context_get<'a, A: OwnerGetAdmission<'a>>(
    admission: &A,
    opened: Option<&OpenedReadDependencies>,
    query: &[(&str, &str)],
) -> OwnerGetReply {
    // Admit the exact already-verified context metadata target before looking
    // at dependencies. A missing label snapshot must not mask a refusal.
    let owner = match admission.admit_context_preference(query) {
        Ok(owner) => owner,
        Err(OwnerReadError::Denied) => return error(403, "forbidden"),
        Err(OwnerReadError::ReadCapabilityDisabled) => {
            return error(403, "read_capability_disabled")
        }
        Err(_) => return error(500, "context preferences unavailable"),
    };
    let Some(opened) = opened else {
        return error(503, "read service unavailable");
    };
    let Ok(labels) = opened.context_model_labels() else {
        // Unavailable is not the same fact as both model labels known unset.
        return error(503, "context model labels unavailable");
    };
    match opened.store().owner_context_preferences(owner, labels) {
        Ok(body) => OwnerGetReply::Handled { status: 200, body },
        // Includes unverified malformed legacy JSON/numeric facts, never
        // fabricated defaults or a fallback to a different authority.
        Err(_) => error(500, "context preferences unavailable"),
    }
}

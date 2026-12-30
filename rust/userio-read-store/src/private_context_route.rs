//! Private display-only context preference GET. The same opened read
//! dependency supplies store and immutable public model labels. No environment,
//! credential parsing, model operation, authority construction or listener.
use crate::{
    context_model_labels::PublicContextModelLabels,
    owner_context_preference::ContextPreferenceError,
    AdmittedOwner, ReadStore,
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

fn route_context_projection<'a, A: OwnerGetAdmission<'a>, T>(
    admission: &A,
    opened: Option<&OpenedReadDependencies>,
    query: &[(&str, &str)],
    project: impl FnOnce(&ReadStore, &AdmittedOwner<'a>, &PublicContextModelLabels)
        -> Result<T, ContextPreferenceError>,
) -> Result<T, OwnerGetReply> {
    // Shared exact existing admission before dependencies.
    let owner = match admission.admit_context_preference(query) {
        Ok(owner) => owner,
        Err(OwnerReadError::Denied) => return Err(error(403, "forbidden")),
        Err(OwnerReadError::ReadCapabilityDisabled) => {
            return Err(error(403, "read_capability_disabled"));
        }
        Err(_) => return Err(error(500, "context preferences unavailable")),
    };
    let Some(opened) = opened else {
        return Err(error(503, "read service unavailable"));
    };
    let Ok(labels) = opened.context_model_labels() else {
        // Unavailable is not the same fact as both model labels known unset.
        return Err(error(503, "context model labels unavailable"));
    };
    project(opened.store(), owner, labels)
        .map_err(|_| error(500, "context preferences unavailable"))
}

pub(super) fn route_context_get<'a, A: OwnerGetAdmission<'a>>(
    admission: &A,
    opened: Option<&OpenedReadDependencies>,
    query: &[(&str, &str)],
) -> OwnerGetReply {
    match route_context_projection(admission, opened, query, ReadStore::owner_context_preferences) {
        Ok(body) => OwnerGetReply::Handled { status: 200, body },
        Err(refusal) => refusal,
    }
}

pub(super) fn route_context_wire<'a, A: OwnerGetAdmission<'a>>(
    admission: &A,
    opened: Option<&OpenedReadDependencies>,
    query: &[(&str, &str)],
) -> Result<Vec<u8>, OwnerGetReply> {
    route_context_projection(admission, opened, query, ReadStore::owner_context_wire_body)
}

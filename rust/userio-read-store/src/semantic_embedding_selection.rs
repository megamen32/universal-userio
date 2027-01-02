//! Nonsecret identity and initial embedding-transport precedence for the
//! exact retained semantic request. A selected mesh socket is presence only,
//! not socket/peer/task custody. No credential/CA/endpoint access, task send,
//! provider request, transport receipt, actual fallback or authorization.
use super::{
    select_semantic_defaults, BoundQdrantQueryMetadata, ObservedRequestMetadata,
    SelectedSemanticQueryDefaults, SemanticQueryPreparationError,
};
use crate::search_request_params::python_strip;
use std::ffi::OsString;
use userio_core::semantic_embedding_response::{
    expected_response_model, EmbeddingResponseContract, EmbeddingResponseError, EmbeddingTransport,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum EmbeddingSelectionError {
    Metadata(SemanticQueryPreparationError),
    Identity(EmbeddingResponseError),
    InvalidDimensions,
    Changed,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum InitialEmbeddingLeg {
    DirectHttp,
    MeshAttemptRequired,
}

/// Raw model strings and pins are private, never Debug or serialized. This
/// is selected identity metadata only; no credential, endpoint or grant.
#[derive(Eq, PartialEq)]
struct SelectedEmbeddingIdentity {
    leg: InitialEmbeddingLeg,
    model: String,
    response_pin: Option<String>,
    dimensions: usize,
    batch_size: usize,
}

const MESH_SOCKET: &str = "USERIO_MESH_CORE_SOCKET";

struct SelectedEmbeddingDefaults {
    query: SelectedSemanticQueryDefaults,
    mesh_selected: bool,
}

fn select_embedding_defaults(
    mut select: impl FnMut(&str) -> Option<OsString>,
) -> Result<SelectedEmbeddingDefaults, EmbeddingSelectionError> {
    let query = select_semantic_defaults(&mut select).map_err(EmbeddingSelectionError::Metadata)?;
    // Legacy tests truthiness of the process-selected socket value only on
    // the embedding branch. Keep presence only: no path or socket custody.
    let mesh_selected = select(MESH_SOCKET).is_some_and(|value| !value.is_empty());
    Ok(SelectedEmbeddingDefaults {
        query,
        mesh_selected,
    })
}

fn select_initial_identity(
    request: &BoundQdrantQueryMetadata<'_, '_, '_>,
    selected: &SelectedEmbeddingDefaults,
) -> Result<SelectedEmbeddingIdentity, EmbeddingSelectionError> {
    request
        .recheck_with_defaults(&selected.query)
        .map_err(EmbeddingSelectionError::Metadata)?;
    project_initial_identity(&request.observed, selected)
}

// Same selected identity projection from the actual same-store snapshot;
// not a transport/credential receipt or a provider effect.
fn project_initial_identity(
    observed: &ObservedRequestMetadata,
    selected: &SelectedEmbeddingDefaults,
) -> Result<SelectedEmbeddingIdentity, EmbeddingSelectionError> {
    let dimensions = observed
        .embedding_dimensions
        .parse::<usize>()
        .ok()
        .filter(|v| *v > 0)
        .ok_or(EmbeddingSelectionError::InvalidDimensions)?;
    // Legacy semantic search calls embed with exactly one query element.
    let batch_size = 1;
    let contract = EmbeddingResponseContract {
        identity_version: python_strip(&selected.query.identity.values[5]),
        expected_http_model: python_strip(&selected.query.identity.values[6]),
        expected_mesh_model: python_strip(&selected.query.identity.values[7]),
        dimensions,
        batch_size,
    };
    let (leg, transport) = if selected.mesh_selected {
        (
            InitialEmbeddingLeg::MeshAttemptRequired,
            EmbeddingTransport::Mesh,
        )
    } else {
        (InitialEmbeddingLeg::DirectHttp, EmbeddingTransport::Http)
    };
    let pin =
        expected_response_model(&contract, transport).map_err(EmbeddingSelectionError::Identity)?;
    // Legacy only enters HTTP fallback if an actual mesh run returns None.
    // No such receipt exists natively. Mesh-selected is NOT permission to
    // use HTTP fallback, even if an HTTP response pin is present. A mesh
    // unknown outcome, invalid result or missing pin cannot be downgraded.
    Ok(SelectedEmbeddingIdentity {
        leg,
        model: observed.embedding_model.clone(),
        response_pin: pin.map(str::to_owned),
        dimensions,
        batch_size,
    })
}

pub(super) struct BoundEmbeddingSelection<'borrow, 'query, 'store, 'request> {
    request: &'borrow BoundQdrantQueryMetadata<'query, 'store, 'request>,
    selected: SelectedEmbeddingIdentity,
}

impl<'query, 'store, 'request> BoundQdrantQueryMetadata<'query, 'store, 'request> {
    pub(super) fn observe_initial_embedding_selection<'borrow>(
        &'borrow self,
    ) -> Result<BoundEmbeddingSelection<'borrow, 'query, 'store, 'request>, EmbeddingSelectionError>
    {
        // Current process selector is the exact existing deployment source.
        // No value of the mesh path is retained or used for any access.
        let defaults = select_embedding_defaults(|name| std::env::var_os(name))?;
        self.observe_with_selected_embedding_defaults(&defaults)
    }
    fn observe_with_selected_embedding_defaults<'borrow>(
        &'borrow self,
        defaults: &SelectedEmbeddingDefaults,
    ) -> Result<BoundEmbeddingSelection<'borrow, 'query, 'store, 'request>, EmbeddingSelectionError>
    {
        let selected = select_initial_identity(self, defaults)?;
        Ok(BoundEmbeddingSelection {
            request: self,
            selected,
        })
    }
}

impl BoundEmbeddingSelection<'_, '_, '_, '_> {
    pub(super) fn recheck(&self) -> Result<(), EmbeddingSelectionError> {
        let defaults = select_embedding_defaults(|name| std::env::var_os(name))?;
        self.recheck_with_defaults(&defaults)
    }
    fn recheck_with_defaults(
        &self,
        defaults: &SelectedEmbeddingDefaults,
    ) -> Result<(), EmbeddingSelectionError> {
        if select_initial_identity(self.request, defaults)? != self.selected {
            return Err(EmbeddingSelectionError::Changed);
        }
        Ok(())
    }
}

#[path = "semantic_provider_credential_custody.rs"]
mod provider_credential_custody;

#[cfg(test)]
mod tests {
    use super::super::super::super::super::tests::{
        configured_metadata::configured_fixture, Fixture,
    };
    use super::super::{
        tests::{register, retained, setup, HEADERS, OWNER, ROUTE},
        ENABLED,
    };
    use super::*;

    pub(super) fn selected(
        version: &str,
        http: &str,
        mesh: &str,
        socket: Option<&str>,
    ) -> SelectedEmbeddingDefaults {
        select_embedding_defaults(|name| match name {
            "USERIO_SEARCH_QDRANT_URL" => Some("fixture-q".into()),
            "USERIO_SEARCH_QDRANT_COLLECTION" => Some("fictional-collection".into()),
            "USERIO_SEARCH_EMBEDDING_URL" => Some("fixture-e".into()),
            "USERIO_SEARCH_EMBEDDING_MODEL" => Some("fixture-request-model".into()),
            "USERIO_SEARCH_EMBEDDING_DIMENSIONS" => Some("1024".into()),
            "USERIO_SEARCH_RESPONSE_IDENTITY_VERSION" => Some(version.into()),
            "USERIO_SEARCH_EXPECTED_HTTP_MODEL" => Some(http.into()),
            "USERIO_SEARCH_EXPECTED_MESH_MODEL" => Some(mesh.into()),
            ENABLED => Some("1".into()),
            MESH_SOCKET => socket.map(Into::into),
            _ => panic!("unexpected nonsecret selector"),
        })
        .unwrap()
    }

    #[test]
    fn actual_semantic_metadata_binds_first_leg_and_distinct_response_pin() {
        let fixture = Fixture::new();
        let path = configured_fixture(&fixture, "semantic-embedding-selection.sqlite");
        setup(&path);
        let direct = selected("v1", "fictional-http", "fictional-mesh", None);
        register(&path, OWNER, &direct.query);
        let runtime = retained(&path);
        let bound = runtime
            .verify_private_retained_semantic_message("GET", ROUTE, &HEADERS)
            .unwrap();
        let request = runtime
            .prepare_with_selected_semantic_defaults(&bound, &direct.query)
            .unwrap();
        let observed = request
            .observe_with_selected_embedding_defaults(&direct)
            .unwrap();
        assert!(observed.selected.leg == InitialEmbeddingLeg::DirectHttp);
        assert_eq!(
            observed.selected.response_pin.as_deref(),
            Some("fictional-http")
        );
        assert_eq!(observed.selected.model, "fixture-request-model");
        assert_eq!(observed.selected.dimensions, 1024);
        assert_eq!(observed.selected.batch_size, 1);
        observed.recheck_with_defaults(&direct).unwrap();
        let empty_mesh = selected("v1", "fictional-http", "fictional-mesh", Some(""));
        observed.recheck_with_defaults(&empty_mesh).unwrap();
        // Nonempty process value is selected even if all whitespace.
        let mesh = selected("v1", "fictional-http", "fictional-mesh", Some(" "));
        assert_eq!(
            observed.recheck_with_defaults(&mesh),
            Err(EmbeddingSelectionError::Changed)
        );
        let pending = request
            .observe_with_selected_embedding_defaults(&mesh)
            .unwrap();
        assert!(pending.selected.leg == InitialEmbeddingLeg::MeshAttemptRequired);
        assert_eq!(
            pending.selected.response_pin.as_deref(),
            Some("fictional-mesh")
        );
        pending.recheck_with_defaults(&mesh).unwrap();
        assert_eq!(
            pending.recheck_with_defaults(&direct),
            Err(EmbeddingSelectionError::Changed)
        );
    }

    #[test]
    fn missing_selected_pin_and_unknown_version_refuse_no_other_leg_fallback() {
        for (name, version, http, mesh, socket, expected) in [
            (
                "missing-http",
                "v1",
                "",
                "fictional-mesh",
                None,
                EmbeddingResponseError::MissingIdentityPin,
            ),
            (
                "missing-mesh",
                "v1",
                "fictional-http",
                "",
                Some("fictional"),
                EmbeddingResponseError::MissingIdentityPin,
            ),
            (
                "future-version",
                "v2",
                "fictional-http",
                "fictional-mesh",
                Some("fictional"),
                EmbeddingResponseError::UnsupportedIdentityVersion,
            ),
        ] {
            let fixture = Fixture::new();
            let path = configured_fixture(&fixture, &format!("{name}.sqlite"));
            setup(&path);
            let defaults = selected(version, http, mesh, socket);
            register(&path, OWNER, &defaults.query);
            let runtime = retained(&path);
            let bound = runtime
                .verify_private_retained_semantic_message("GET", ROUTE, &HEADERS)
                .unwrap();
            let request = runtime
                .prepare_with_selected_semantic_defaults(&bound, &defaults.query)
                .unwrap();
            assert_eq!(
                request
                    .observe_with_selected_embedding_defaults(&defaults)
                    .err(),
                Some(EmbeddingSelectionError::Identity(expected))
            );
        }
    }

    #[test]
    fn legacy_unpinned_version_is_not_a_transport_receipt() {
        let fixture = Fixture::new();
        let path = configured_fixture(&fixture, "unpinned-embedding-selection.sqlite");
        setup(&path);
        let selected = selected("", "fictional-http", "fictional-mesh", Some("fictional"));
        register(&path, OWNER, &selected.query);
        let runtime = retained(&path);
        let bound = runtime
            .verify_private_retained_semantic_message("GET", ROUTE, &HEADERS)
            .unwrap();
        let request = runtime
            .prepare_with_selected_semantic_defaults(&bound, &selected.query)
            .unwrap();
        let pending = request
            .observe_with_selected_embedding_defaults(&selected)
            .unwrap();
        assert!(pending.selected.leg == InitialEmbeddingLeg::MeshAttemptRequired);
        assert_eq!(pending.selected.response_pin, None);
    }
}

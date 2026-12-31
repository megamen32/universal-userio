//! Dormant exact configured-service owner proof for the existing GET /v1/search.
//! The existing four metadata transport targets are unchanged. No search
//! execution, coverage query, response, public route or general owner grant.
use super::{NativeReadReply, NativeReadRuntimeHandle};
use crate::{
    auth_startup_config::{EmptyInboundRegistrationWitness, SelectedAuthStartup},
    configured_auth_match::ProxyRouteEligibility,
    configured_owner_principal::{ConfiguredOwnerFacts, VerifiedConfiguredOwner},
    http_credential_dispatch::ObservedHttpCredential,
    principal_resolution::{PrincipalOrigin, ResolvedPrincipal},
    private_read_target::{parse_read_target, ParsedReadTarget},
    read_process_startup::combined_selection::combined_runtime::PrivateCombinedReadRuntime,
    search_private_entry::prepare_exact_search,
    search_request_params::{SearchRequestError, VerifiedSearchQuery},
    AdmittedOwner, ReadStore,
};
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

const SEARCH_PATH: &str = "/v1/search";

#[derive(Eq, PartialEq)]
struct SearchCapabilities {
    read: bool,
    subscribe: bool,
    send: bool,
    download: bool,
}

/// Private observation of this exact request, retained runtime and actual
/// authenticated configured principal. No public fields or conversion to an
/// owner, arbitrary route, mask, general admission, or executable query.
pub(super) struct BoundConfiguredSearch<'store, 'request> {
    runtime: &'store NativeReadRuntimeHandle,
    policy: &'store SelectedAuthStartup,
    inbound: EmptyInboundRegistrationWitness<'store>,
    outer: ResolvedPrincipal<ObservedHttpCredential<'store>>,
    inner: ResolvedPrincipal<ObservedHttpCredential<'store>>,
    capabilities: SearchCapabilities,
    raw_target: &'request str,
    parsed: ParsedReadTarget<'request>,
}

/// Backend-private wire values kept in this one private configured
/// semantic composition tree. No getter, Debug, Serialize or public owner.
/// The actual fixed POST child serializes model/input locally only.
struct BackendEmbeddingPostBody {
    shape: userio_core::semantic_embedding_request::SemanticEmbeddingQueryShape,
    model: String,
    input: [String; 1],
}

fn refused(status: u16, error: &str) -> NativeReadReply {
    NativeReadReply {
        status,
        body: json!({"error":error}),
    }
}
fn unavailable() -> NativeReadReply {
    refused(503, "read service unavailable")
}
fn forbidden() -> NativeReadReply {
    refused(403, "forbidden")
}
fn request_error(error: SearchRequestError) -> NativeReadReply {
    let (status, reason) = error.response();
    refused(status, reason)
}

fn configured_only<'receipt, 'store>(
    observed: &'receipt ResolvedPrincipal<ObservedHttpCredential<'store>>,
) -> Result<&'receipt VerifiedConfiguredOwner<'store>, NativeReadReply> {
    if observed.origin() != PrincipalOrigin::ConfiguredService {
        return Err(unavailable());
    }
    match observed.principal() {
        ObservedHttpCredential::Configured(verified) => Ok(verified),
        // Never reinterpret another principal as the configured owner.
        _ => Err(unavailable()),
    }
}

fn current_capabilities<'store>(
    store: &'store ReadStore,
    owner: &VerifiedConfiguredOwner<'store>,
) -> Result<SearchCapabilities, NativeReadReply> {
    let observed = store
        .observe_configured_capabilities(owner)
        .map_err(|_| unavailable())?;
    let values = observed.current_values().map_err(|_| unavailable())?;
    Ok(SearchCapabilities {
        read: values.read(),
        subscribe: values.subscribe(),
        send: values.send(),
        download: values.download(),
    })
}

impl NativeReadRuntimeHandle {
    /// Actual ordinary legacy GET has an inbound gate, outer restricted
    /// principal observation, inner allow_proxy principal, then route read
    /// capability. Only the existing positive configured-service branch is
    /// implemented: legacy store.owner gives a service_account principal
    /// with read_only=false and no meeting/messenger restrictions. Other
    /// principal kinds and unproved inbound state stay unavailable.
    fn verify_private_configured_search<'store, 'request>(
        &'store self,
        policy: &'store SelectedAuthStartup,
        method: &str,
        raw_target: &'request str,
        headers: &[(&str, &str)],
        now: f64,
    ) -> Result<BoundConfiguredSearch<'store, 'request>, NativeReadReply> {
        let proof =
            self.observe_private_configured_search(policy, method, raw_target, headers, now)?;
        self.recheck_private_configured_search(&proof)?;
        Ok(proof)
    }

    // Shared private credential observation before either exact mode gate.
    // No caller outside this module can consume the incomplete observation.
    fn observe_private_configured_search<'store, 'request>(
        &'store self,
        policy: &'store SelectedAuthStartup,
        method: &str,
        raw_target: &'request str,
        headers: &[(&str, &str)],
        now: f64,
    ) -> Result<BoundConfiguredSearch<'store, 'request>, NativeReadReply> {
        if method != "GET" {
            return Err(forbidden());
        }
        let parsed = parse_read_target(raw_target).map_err(|_| forbidden())?;
        if parsed.path != SEARCH_PATH {
            return Err(forbidden());
        }
        if !now.is_finite() {
            return Err(unavailable());
        }
        let inbound = policy
            .empty_inbound_registration_witness()
            .ok_or_else(unavailable)?;
        if !inbound.proves_no_inbound_match_for(policy) {
            return Err(unavailable());
        }

        let store = self.service().store();
        let outer = store
            .observe_http_credentials(policy, headers, now, Some(ProxyRouteEligibility::Denied))
            .map_err(|_| unavailable())?
            .ok_or_else(unavailable)?;
        // Legacy outer restriction gates cannot be inferred merely from a
        // credential. The exact configured owner receipt is the only
        // supported unrestricted-origin observation in this private branch.
        configured_only(&outer)?
            .current_identity(store)
            .map_err(|_| unavailable())?;
        let inner = store
            .observe_http_credentials(policy, headers, now, Some(ProxyRouteEligibility::Allowed))
            .map_err(|_| unavailable())?
            .ok_or_else(unavailable)?;
        let outer_owner = configured_only(&outer)?;
        let inner_owner = configured_only(&inner)?;
        if outer_owner
            .current_identity(store)
            .map_err(|_| unavailable())?
            != inner_owner
                .current_identity(store)
                .map_err(|_| unavailable())?
        {
            return Err(unavailable());
        }
        let capabilities = current_capabilities(store, inner_owner)?;
        let proof = BoundConfiguredSearch {
            runtime: self,
            policy,
            inbound,
            outer,
            inner,
            capabilities,
            raw_target,
            parsed,
        };
        Ok(proof)
    }

    /// Recheck the retained same runtime, exact raw/ordered decoded query,
    /// existing configured identity and capability observation. The temporary
    /// admitted owner is consumed only by the already-existing exact-search
    /// parameter stage; no owner or prepared resource escapes this boundary.
    /// No search SQL, coverage count, provider or public transport call.
    fn recheck_private_configured_search(
        &self,
        bound: &BoundConfiguredSearch<'_, '_>,
    ) -> Result<(), NativeReadReply> {
        let inner_facts = self.recheck_private_configured_search_identity(bound)?;
        let owner = AdmittedOwner::from_admission(inner_facts.user_id()).ok_or_else(unavailable)?;
        let pairs = bound.parsed.query_pairs();
        let _prepared = prepare_exact_search(
            VerifiedSearchQuery {
                owner: &owner,
                read: bound.capabilities.read,
                decoded_query: &pairs,
            },
            &pairs,
        )
        .map_err(request_error)?;
        if bound.capabilities.download {
            return Err(refused(503, "attachment search unavailable"));
        }
        Ok(())
    }

    // Shared read-only recheck. This is never sufficient for mode admission.
    fn recheck_private_configured_search_identity<'proof>(
        &self,
        bound: &'proof BoundConfiguredSearch<'_, '_>,
    ) -> Result<&'proof ConfiguredOwnerFacts, NativeReadReply> {
        if !std::ptr::eq(self, bound.runtime) {
            return Err(forbidden());
        }
        let parsed = parse_read_target(bound.raw_target).map_err(|_| forbidden())?;
        if parsed.path != SEARCH_PATH || parsed != bound.parsed {
            return Err(forbidden());
        }
        if !bound.inbound.proves_no_inbound_match_for(bound.policy) {
            return Err(unavailable());
        }
        let store = self.service().store();
        let outer = configured_only(&bound.outer)?;
        let inner = configured_only(&bound.inner)?;
        let capabilities = current_capabilities(store, inner)?;
        if capabilities != bound.capabilities {
            return Err(unavailable());
        }
        let outer_facts = outer.current_identity(store).map_err(|_| unavailable())?;
        let inner_facts = inner.current_identity(store).map_err(|_| unavailable())?;
        if outer_facts != inner_facts || inner_facts.role() != "owner" {
            return Err(unavailable());
        }
        // The actual /v1/search route rejects read-disabled before parameter
        // validation. Unsupported exact/text/attachment modes are separate
        // availability refusals, never additional identity grants.
        if !capabilities.read {
            return Err(request_error(SearchRequestError::ReadDisabled));
        }
        Ok(inner_facts)
    }
}

impl PrivateCombinedReadRuntime {
    /// Dormant entry using only the actual retained read/auth pair and current
    /// process clock. No caller-supplied policy, store, owner, or grant.
    /// This is deliberately not called by the existing transport dispatcher.
    pub(super) fn verify_private_retained_search<'store, 'request>(
        &'store self,
        method: &str,
        raw_target: &'request str,
        headers: &[(&str, &str)],
    ) -> Result<BoundConfiguredSearch<'store, 'request>, NativeReadReply> {
        let elapsed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| unavailable())?;
        self.verify_private_retained_search_at(method, raw_target, headers, elapsed.as_secs_f64())
    }

    fn verify_private_retained_search_at<'store, 'request>(
        &'store self,
        method: &str,
        raw_target: &'request str,
        headers: &[(&str, &str)],
        now: f64,
    ) -> Result<BoundConfiguredSearch<'store, 'request>, NativeReadReply> {
        let (runtime, policy) = self.retained_pair();
        runtime.verify_private_configured_search(policy, method, raw_target, headers, now)
    }

    pub(super) fn recheck_private_retained_search(
        &self,
        bound: &BoundConfiguredSearch<'_, '_>,
    ) -> Result<(), NativeReadReply> {
        let (runtime, policy) = self.retained_pair();
        if !std::ptr::eq(policy, bound.policy) {
            return Err(forbidden());
        }
        runtime.recheck_private_configured_search(bound)
    }
}

#[path = "read_configured_semantic_admission.rs"]
mod configured_semantic_admission;

#[path = "search_coverage_configuration.rs"]
mod coverage_configuration;
#[cfg(feature = "raw-http-transport")]
pub(super) use coverage_configuration::primary_exact_mcp_search;
pub(super) use coverage_configuration::{direct_exact_http_message_search, direct_search_public_metadata, TextCoverageCache};

#[cfg(test)]
#[path = "read_configured_search_admission_tests.rs"]
mod tests;

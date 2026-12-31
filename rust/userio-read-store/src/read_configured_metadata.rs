//! Private proof for configured-service ordinary exact owner GET paths.
//! Metadata plus existing verified owner-bound conversation reads. No public receiver, other target, or fallback principal.
//! The request proof is minted by actual verification, not by caller identity,
//! inferred scope, or lack of a refusal.
use super::{NativeReadReply, NativeReadRuntimeHandle};
use crate::{
    auth_startup_config::{EmptyInboundRegistrationWitness, SelectedAuthStartup},
    configured_auth_match::ProxyRouteEligibility,
    configured_owner_principal::VerifiedConfiguredOwner,
    http_credential_dispatch::ObservedHttpCredential,
    principal_resolution::{PrincipalOrigin, ResolvedPrincipal},
    private_read_target::{parse_read_target, ParsedReadTarget},
    AdmittedOwner, ReadStore,
};
use serde_json::json;

#[path = "read_configured_metadata_target.rs"]
mod target;
use target::ConfiguredMetadataTarget;

#[cfg(feature = "raw-http-transport")]
pub(super) fn configured_metadata_target_supported(raw_target: &str) -> bool {
    target::supported(raw_target)
}

#[derive(Eq, PartialEq)]
struct ObservedMetadataCapabilities {
    read: bool,
    subscribe: bool,
    send: bool,
    download: bool,
}

/// Private, single-use exact request proof. It can only be constructed here
/// from the two existing configured verification stages, a witnessed inbound
/// configuration, and observed capability values. No caller-supplied owner or
/// permission mask, and no public constructor or transport activation.
pub(super) struct BoundConfiguredMetadata<'s, 'r> {
    runtime: &'s NativeReadRuntimeHandle,
    policy: &'s SelectedAuthStartup,
    inbound: EmptyInboundRegistrationWitness<'s>,
    outer: ResolvedPrincipal<ObservedHttpCredential<'s>>,
    inner: ResolvedPrincipal<ObservedHttpCredential<'s>>,
    capabilities: ObservedMetadataCapabilities,
    raw_target: &'r str,
    parsed: ParsedReadTarget<'r>,
    target: ConfiguredMetadataTarget,
}

/// Single-use, exact configured webhook self-metadata receipt. Its fields
/// are private to the configured request verifier; no caller can construct
/// it from an owner ID or resource capability. The separate projection
/// rechecks that both verified configured owners still name the same owner
/// on the same retained store before and after the fixed read.
pub(crate) struct ConfiguredWebhookMetadataReceipt<'a, 's> {
    store: &'a ReadStore,
    outer: &'a VerifiedConfiguredOwner<'s>,
    inner: &'a VerifiedConfiguredOwner<'s>,
}

impl ConfiguredWebhookMetadataReceipt<'_, '_> {
    pub(crate) fn owner_for(&self, store: &ReadStore) -> Option<&str> {
        if !std::ptr::eq(self.store, store) {
            return None;
        }
        let outer = self.outer.current_identity(store).ok()?;
        let inner = self.inner.current_identity(store).ok()?;
        (outer == inner && inner.role() == "owner").then(|| inner.user_id())
    }
}

/// Exact configured source cursor receipt. Only the matching authenticated
/// raw request can construct this; no resource-read grant and no source can
/// be selected by a caller subsequent to verification.
pub(crate) struct ConfiguredSourceCursorReceipt<'a, 's, 'r> {
    store: &'a ReadStore,
    outer: &'a VerifiedConfiguredOwner<'s>,
    inner: &'a VerifiedConfiguredOwner<'s>,
    capabilities: &'a ObservedMetadataCapabilities,
    raw_target: &'r str,
}

impl ConfiguredSourceCursorReceipt<'_, '_, '_> {
    pub(crate) fn raw_target(&self) -> &str {
        self.raw_target
    }

    pub(crate) fn owner_for_in_snapshot(
        &self,
        store: &ReadStore,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> Option<&str> {
        if !std::ptr::eq(self.store, store)
            || !std::ptr::eq(&store.connection, &**snapshot)
            || snapshot.is_autocommit()
        {
            return None;
        }
        let outer = self.outer.current_identity(store).ok()?;
        let inner = self.inner.current_identity(store).ok()?;
        let caps = store
            .configured_capabilities_in_snapshot(self.inner, snapshot)
            .ok()?;
        if caps.read() != self.capabilities.read
            || caps.subscribe() != self.capabilities.subscribe
            || caps.send() != self.capabilities.send
            || caps.download() != self.capabilities.download
        {
            return None;
        }
        (outer == inner && inner.role() == "owner").then(|| inner.user_id())
    }
}

fn unavailable() -> NativeReadReply {
    NativeReadReply {
        status: 503,
        body: json!({"error":"read service unavailable"}),
    }
}

fn forbidden() -> NativeReadReply {
    NativeReadReply {
        status: 403,
        body: json!({"error":"forbidden"}),
    }
}

fn configured_receipt<'a, 's>(
    observed: &'a ResolvedPrincipal<ObservedHttpCredential<'s>>,
) -> Result<&'a VerifiedConfiguredOwner<'s>, NativeReadReply> {
    if observed.origin() != PrincipalOrigin::ConfiguredService {
        return Err(unavailable());
    }
    match observed.principal() {
        ObservedHttpCredential::Configured(verified) => Ok(verified),
        // Other legacy principals remain outside this exact private proof,
        // never converted from a credential observation into an owner.
        _ => Err(unavailable()),
    }
}

fn current_capabilities<'store>(
    store: &'store ReadStore,
    verified: &VerifiedConfiguredOwner<'store>,
) -> Result<ObservedMetadataCapabilities, NativeReadReply> {
    let observation = store
        .observe_configured_capabilities(verified)
        .map_err(|_| unavailable())?;
    let values = observation.current_values().map_err(|_| unavailable())?;
    Ok(ObservedMetadataCapabilities {
        read: values.read(),
        subscribe: values.subscribe(),
        send: values.send(),
        download: values.download(),
    })
}

/// Only the exact context receiver requests the existing ordered wire effect.
/// Other configured metadata callers retain their original Value response.
enum ConfiguredMetadataResult {
    Value(NativeReadReply),
    ContextWire(Vec<u8>),
}
impl From<NativeReadReply> for ConfiguredMetadataResult {
    fn from(reply: NativeReadReply) -> Self {
        Self::Value(reply)
    }
}

impl NativeReadRuntimeHandle {
    pub(super) fn verify_private_configured_metadata<'s, 'r>(
        &'s self,
        policy: &'s SelectedAuthStartup,
        method: &str,
        raw_target: &'r str,
        headers: &[(&str, &str)],
        now: f64,
    ) -> Result<BoundConfiguredMetadata<'s, 'r>, NativeReadReply> {
        // This is a conservative exact ordinary origin-form subset: no
        // alternative route, query, path alias, or capability inferred from
        // externally selected data.
        if method != "GET" {
            return Err(forbidden());
        }
        let target = ConfiguredMetadataTarget::from_raw(raw_target).ok_or_else(forbidden)?;
        let parsed = parse_read_target(raw_target).map_err(|_| forbidden())?;
        if !target.matches_raw(raw_target, &parsed) {
            return Err(forbidden());
        }
        if !now.is_finite() {
            return Err(unavailable());
        }

        // Legacy GET first checks inbound credentials. An authoritative empty
        // registration list is the only supported positive observation here.
        // Unknown/nonempty registrations cannot silently become an empty list.
        let inbound = policy
            .empty_inbound_registration_witness()
            .ok_or_else(unavailable)?;
        if !inbound.proves_no_inbound_match_for(policy) {
            return Err(unavailable());
        }

        let store = self.service.store();
        // Preserve the actual legacy ordinary GET's outer and authenticated
        // principal stages. Only an independently validated configured service
        // match at each stage is supported. A stored, visitor, web, or proxy
        // result never supplies identity for this path.
        let outer = store
            .observe_http_credentials(policy, headers, now, Some(ProxyRouteEligibility::Denied))
            .map_err(|_| unavailable())?
            .ok_or_else(unavailable)?;
        let inner = {
            let outer_receipt = configured_receipt(&outer)?;
            outer_receipt
                .current_identity(store)
                .map_err(|_| unavailable())?;
            store
                .observe_http_credentials(
                    policy,
                    headers,
                    now,
                    Some(ProxyRouteEligibility::Allowed),
                )
                .map_err(|_| unavailable())?
                .ok_or_else(unavailable)?
        };
        let capabilities = {
            let outer_receipt = configured_receipt(&outer)?;
            let inner_receipt = configured_receipt(&inner)?;
            // The configured service verifier supplies actual same-store
            // configured-owner identity, not restriction/owner claims from a
            // request. No restricted legacy principal can reach this branch.
            if outer_receipt
                .current_identity(store)
                .map_err(|_| unavailable())?
                != inner_receipt
                    .current_identity(store)
                    .map_err(|_| unavailable())?
            {
                return Err(unavailable());
            }
            current_capabilities(store, inner_receipt)?
        };
        Ok(BoundConfiguredMetadata {
            runtime: self,
            policy,
            inbound,
            outer,
            inner,
            capabilities,
            raw_target,
            parsed,
            target,
        })
    }

    pub(super) fn serve_private_configured_metadata(
        &self,
        bound: BoundConfiguredMetadata<'_, '_>,
    ) -> NativeReadReply {
        match self.finish_private_configured_metadata(bound, false) {
            Ok(ConfiguredMetadataResult::Value(reply)) | Err(reply) => reply,
            Ok(ConfiguredMetadataResult::ContextWire(_)) => unavailable(),
        }
    }

    /// The actual receiver may consume the exact ordered context wire once;
    /// the same completion proof remains mandatory, with no second read.
    pub(super) fn serve_private_configured_context_wire(
        &self,
        bound: BoundConfiguredMetadata<'_, '_>,
    ) -> Result<Vec<u8>, NativeReadReply> {
        match self.finish_private_configured_metadata(bound, true) {
            Ok(ConfiguredMetadataResult::ContextWire(bytes)) => Ok(bytes),
            Err(reply) => Err(reply),
            Ok(ConfiguredMetadataResult::Value(_)) => Err(unavailable()),
        }
    }
}

#[path = "read_configured_metadata_completion.rs"]
mod completion;
#[path = "read_configured_metadata_owner_dispatch.rs"]
mod owner_dispatch;

/// Exact legacy claim/log-only REST detail shared by configured and actual
/// direct stored/web principal paths after their independent read admission.
fn claim_log_rest_reply(
    owner: &AdmittedOwner<'_>,
    event_seq: i64,
    snapshot: &rusqlite::Transaction<'_>,
) -> Result<NativeReadReply, NativeReadReply> {
    use crate::{
        workspace_chat_policy::ReadCapabilityFact,
        workspace_chat_policy_reader::claim_log::ClaimLogReadError,
        workspace_claims_base_schema::validate_workspace_claims_read_snapshot, ReadStore,
    };
    validate_workspace_claims_read_snapshot(snapshot).map_err(|_| unavailable())?;
    match ReadStore::workspace_claim_log_read_in_snapshot(
        owner,
        event_seq,
        ReadCapabilityFact::Enabled,
        snapshot,
    ) {
        Ok(body) => Ok(NativeReadReply {
            status: 200,
            body: json!({"claim":body["claim"],"log":body["log"]}),
        }),
        Err(ClaimLogReadError::ClaimNotFound) => Ok(NativeReadReply {
            status: 404,
            body: json!({"error":"'workspace claim not found'"}),
        }),
        Err(_) => Err(unavailable()),
    }
}

// Unactivated single-call composition; existing verification stays unchanged.
#[allow(dead_code)]
#[path = "read_combined_configured_dispatch.rs"]
mod combined_dispatch;

#[path = "read_staged_direct_metadata.rs"]
mod staged_direct_metadata;
pub(crate) use staged_direct_metadata::DirectWebhookMetadataReceipt;

#[cfg(test)]
mod claim_log_rest_tests {
    use super::*;
    #[test]
    fn exact_rest_claim_log_detail_owner_and_order_no_token() {
        let mut db = rusqlite::Connection::open_in_memory().unwrap();
        let mut tx = db.transaction().unwrap();
        crate::workspace_claims_base_schema::stage_workspace_claims_base(&mut tx).unwrap();
        tx.execute_batch("INSERT INTO workspace_claims VALUES('owner',7,'worker','secret-hash','done',20,1,1,20,20,NULL),('foreign',8,'foreign','hidden','done',20,1,1,20,20,NULL);INSERT INTO workspace_claim_log VALUES(2,'owner',7,'worker','completed',20,NULL),(1,'owner',7,'worker','claimed',1,NULL),(3,'foreign',7,'foreign','claimed',2,NULL);").unwrap();
        let owner = AdmittedOwner::from_admission("owner").unwrap();
        let reply =
            claim_log_rest_reply(&owner, 7, &tx).unwrap_or_else(|_| panic!("exact REST detail"));
        assert_eq!(reply.status, 200);
        assert!(reply.body.get("ok").is_none());
        assert_eq!(reply.body["log"].as_array().unwrap().len(), 2);
        assert_eq!(reply.body["log"][0]["id"], 1);
        assert_eq!(reply.body["log"][1]["id"], 2);
        assert!(!reply.body.to_string().contains("secret-hash"));
        assert_eq!(
            claim_log_rest_reply(&owner, 8, &tx)
                .unwrap_or_else(|_| panic!("not found reply"))
                .status,
            404
        );
        tx.rollback().unwrap();
    }
}

fn is_conversation_secretary_path(path: &str) -> bool {
    path.starts_with("/v1/conversations/") && path.ends_with("/secretary")
}
fn secretary_overview_reply(
    owner: &AdmittedOwner<'_>,
    id: &str,
    snapshot: &rusqlite::Transaction<'_>,
) -> Result<NativeReadReply, NativeReadReply> {
    use crate::secretary_store_read::overview::{secretary_overview, OverviewError};
    match secretary_overview(snapshot, owner, id) {
        Ok(body) => Ok(NativeReadReply { status: 200, body }),
        Err(OverviewError::NotFound) => Ok(NativeReadReply {
            status: 404,
            body: json!({"error":"'conversation not found'"}),
        }),
        Err(OverviewError::DraftNotFound) => Ok(NativeReadReply {
            status: 404,
            body: json!({"error":"'draft not found'"}),
        }),
        Err(_) => Err(unavailable()),
    }
}

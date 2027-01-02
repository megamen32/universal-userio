//! Actual selected-stage ordinary REST metadata from the existing direct
//! stored bearer or web-session verifier. No configured owner substitution,
//! proxy admission, provider effect, or new grant for scoped credentials.
use super::*;
use crate::{
    owner_read_router::observed_direct_capabilities,
    private_stored_token::{Scope, StoredGateObservation, VerifiedStoredToken},
    web_session_projection::ObservedWebSession,
};
use std::time::{SystemTime, UNIX_EPOCH};
use userio_core::{RestrictionRefusalObservation, StoredHttpStage};

/// Only the exact admitted direct full-personal metadata dispatch below
/// constructs this receipt. It cannot grant resource read access or select
/// another owner. The originating stored/web credential is rechecked by the
/// staged verifier after the fixed projection.
pub(crate) struct DirectWebhookMetadataReceipt<'a> {
    store: &'a ReadStore,
    owner_id: &'a str,
}

impl DirectWebhookMetadataReceipt<'_> {
    pub(crate) fn owner_for(&self, store: &ReadStore) -> Option<&str> {
        std::ptr::eq(self.store, store).then_some(self.owner_id)
    }
}

fn clock() -> Result<f64, NativeReadReply> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .map_err(|_| unavailable())
}
fn direct_capabilities(
    store: &ReadStore,
    owner: &str,
    read_only: bool,
) -> Result<ObservedMetadataCapabilities, NativeReadReply> {
    let values =
        observed_direct_capabilities(&store.connection, owner).map_err(|_| unavailable())?;
    Ok(ObservedMetadataCapabilities {
        read: values.read(),
        subscribe: values.subscribe(),
        send: values.send() && !read_only,
        download: values.download(),
    })
}
fn stored_gate(
    token: &VerifiedStoredToken<'_>,
    store: &ReadStore,
    now: f64,
    stage: StoredHttpStage,
    path: &str,
) -> Result<(), NativeReadReply> {
    match token
        .observe_http_refusal(&store.connection, now, stage, path)
        .map_err(|_| unavailable())?
    {
        StoredGateObservation::Observed(RestrictionRefusalObservation::NoRefusalObserved) => Ok(()),
        StoredGateObservation::Observed(RestrictionRefusalObservation::Refused(error)) => {
            Err(NativeReadReply {
                status: error.status,
                body: json!({"error":error.error}),
            })
        }
        _ => Err(unavailable()),
    }
}
fn direct_target(target: ConfiguredMetadataTarget) -> bool {
    matches!(
        target,
        ConfiguredMetadataTarget::Reading
            | ConfiguredMetadataTarget::Ai
            | ConfiguredMetadataTarget::Capabilities
            | ConfiguredMetadataTarget::Send
            | ConfiguredMetadataTarget::Context
            | ConfiguredMetadataTarget::IncomingWebhookStatus
            | ConfiguredMetadataTarget::Conversations
            | ConfiguredMetadataTarget::ConversationSearch
            | ConfiguredMetadataTarget::SearchSettings
            | ConfiguredMetadataTarget::SearchIndex
            | ConfiguredMetadataTarget::AnalysisPolicy
            | ConfiguredMetadataTarget::ConversationSecretary
            | ConfiguredMetadataTarget::WorkspaceEvents
            | ConfiguredMetadataTarget::WorkspaceClaimLog
            | ConfiguredMetadataTarget::Inbox
            | ConfiguredMetadataTarget::SourceCursor
            | ConfiguredMetadataTarget::AutoReplyRules
            | ConfiguredMetadataTarget::ProfileShares
            | ConfiguredMetadataTarget::DiagnosticChat
            | ConfiguredMetadataTarget::SourceUploadStatus
            | ConfiguredMetadataTarget::Accounts
            | ConfiguredMetadataTarget::Runtime
            | ConfiguredMetadataTarget::PersonalTokens
    )
}
impl NativeReadRuntimeHandle {
    // This is self-metadata, not an ordinary content read: the legacy full
    // personal request does not require the resource-read preference.
    fn finish_direct_owner_metadata(
        &self,
        owner: &AdmittedOwner<'_>,
        caps: &ObservedMetadataCapabilities,
        raw_target: &str,
        parsed: &ParsedReadTarget<'_>,
        target: ConfiguredMetadataTarget,
        wire_context: bool,
    ) -> Result<ConfiguredMetadataResult, NativeReadReply> {
        if target == ConfiguredMetadataTarget::IncomingWebhookStatus {
            if raw_target != "/v1/webhooks/incoming" || wire_context {
                return Err(forbidden());
            }
            let store = self.service.store();
            let body = store
                .direct_incoming_webhook_status(DirectWebhookMetadataReceipt {
                    store,
                    owner_id: owner.user_id(),
                })
                .map_err(|_| unavailable())?;
            return Ok(NativeReadReply { status: 200, body }.into());
        }
        self.finish_generic_owner_metadata(owner, caps, raw_target, parsed, target, wire_context)
    }

    fn direct_stage_metadata(
        &self,
        policy: &SelectedAuthStartup,
        method: &str,
        raw_target: &str,
        headers: &[(&str, &str)],
        wire_context: bool,
    ) -> Result<Option<ConfiguredMetadataResult>, NativeReadReply> {
        if method != "GET" {
            return Err(forbidden());
        }
        let target = ConfiguredMetadataTarget::from_raw(raw_target).ok_or_else(forbidden)?;
        let parsed = parse_read_target(raw_target).map_err(|_| forbidden())?;
        if !target.matches_raw(raw_target, &parsed)
            || (wire_context && target != ConfiguredMetadataTarget::Context)
        {
            return Err(forbidden());
        }
        let inbound = policy
            .empty_inbound_registration_witness()
            .ok_or_else(unavailable)?;
        if !inbound.proves_no_inbound_match_for(policy) {
            return Err(unavailable());
        }
        let store = self.service.store();
        let resolve = |time| {
            store
                .observe_http_credentials(
                    policy,
                    headers,
                    time,
                    Some(ProxyRouteEligibility::Denied),
                )
                .map_err(|_| unavailable())?
                .ok_or_else(unavailable)
        };
        let now = clock()?;
        let outer = resolve(now)?;
        let inner = resolve(now)?;
        // Existing configured-service branch retains its original complete
        // raw verifier, including exact service-only special targets.
        if outer.origin() == PrincipalOrigin::ConfiguredService
            && inner.origin() == PrincipalOrigin::ConfiguredService
        {
            return Ok(None);
        }
        let host = headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("Host"))
            .map(|(_, value)| *value)
            .unwrap_or("");
        let origin = format!("http://{host}");
        if headers.iter().any(|(name, value)| {
            name.eq_ignore_ascii_case("Origin") && !value.is_empty() && *value != origin
        }) {
            return Err(forbidden());
        }
        match (
            outer.origin(),
            outer.principal(),
            inner.origin(),
            inner.principal(),
        ) {
            (
                PrincipalOrigin::StoredBearer,
                ObservedHttpCredential::Stored(outer),
                PrincipalOrigin::StoredBearer,
                ObservedHttpCredential::Stored(inner),
            ) => {
                if outer.metadata() != inner.metadata() {
                    return Err(unavailable());
                }
                stored_gate(outer, store, now, StoredHttpStage::GetOuter, parsed.path)?;
                stored_gate(
                    inner,
                    store,
                    now,
                    StoredHttpStage::GetAuthenticated,
                    parsed.path,
                )?;
                let metadata = inner.metadata();
                let read_only = match metadata.scope() {
                    Scope::PersonalFull | Scope::OAuthUserio => false,
                    Scope::PersonalReadOnly => true,
                    _ => return Err(unavailable()),
                };
                if matches!(target, ConfiguredMetadataTarget::ProfileShares | ConfiguredMetadataTarget::DiagnosticChat | ConfiguredMetadataTarget::SourceUploadStatus | ConfiguredMetadataTarget::IncomingWebhookStatus | ConfiguredMetadataTarget::PersonalTokens) && read_only {
                    return Err(NativeReadReply {
                        status: 403,
                        body: json!({"error":"read_only_token"}),
                    });
                }
                if !direct_target(target) {
                    return Err(unavailable());
                }
                let caps = direct_capabilities(store, metadata.owner_id(), read_only)?;
                let owner =
                    AdmittedOwner::from_admission(metadata.owner_id()).ok_or_else(unavailable)?;
                let result = self.finish_direct_owner_metadata(
                    &owner,
                    &caps,
                    raw_target,
                    &parsed,
                    target,
                    wire_context,
                );
                let after = clock()?;
                if !outer.still_matches(after).map_err(|_| unavailable())?
                    || !inner.still_matches(after).map_err(|_| unavailable())?
                    || direct_capabilities(store, metadata.owner_id(), read_only)? != caps
                {
                    return Err(unavailable());
                }
                result.map(Some)
            }
            (
                PrincipalOrigin::WebSession,
                ObservedHttpCredential::Web(outer),
                PrincipalOrigin::WebSession,
                ObservedHttpCredential::Web(inner),
            ) => {
                if outer != inner || !direct_target(target) {
                    return Err(unavailable());
                }
                let ObservedWebSession::Projected {
                    user_id,
                    service_account: false,
                    read_only: false,
                    ..
                } = inner
                else {
                    return Err(unavailable());
                };
                let caps = direct_capabilities(store, user_id, false)?;
                let owner = AdmittedOwner::from_admission(user_id).ok_or_else(unavailable)?;
                let result = self.finish_direct_owner_metadata(
                    &owner,
                    &caps,
                    raw_target,
                    &parsed,
                    target,
                    wire_context,
                );
                let fresh = resolve(clock()?)?;
                if !matches!(fresh.principal(),ObservedHttpCredential::Web(value) if value==inner)
                    || direct_capabilities(store, user_id, false)? != caps
                {
                    return Err(unavailable());
                }
                result.map(Some)
            }
            _ => Err(unavailable()),
        }
    }

    pub(crate) fn serve_stage_raw_request(
        &self,
        policy: &SelectedAuthStartup,
        method: &str,
        raw_target: &str,
        headers: &[(&str, &str)],
    ) -> NativeReadReply {
        match self.direct_stage_metadata(policy, method, raw_target, headers, false) {
            Ok(None) => self.serve_configured_raw_request(policy, method, raw_target, headers),
            Ok(Some(ConfiguredMetadataResult::Value(reply))) => reply,
            Err(reply) => reply,
            _ => unavailable(),
        }
    }
    pub(crate) fn serve_stage_raw_context(
        &self,
        policy: &SelectedAuthStartup,
        method: &str,
        raw_target: &str,
        headers: &[(&str, &str)],
    ) -> Result<Vec<u8>, NativeReadReply> {
        match self.direct_stage_metadata(policy, method, raw_target, headers, true)? {
            None => self.serve_configured_raw_context(policy, method, raw_target, headers),
            Some(ConfiguredMetadataResult::ContextWire(bytes)) => Ok(bytes),
            _ => Err(unavailable()),
        }
    }
}

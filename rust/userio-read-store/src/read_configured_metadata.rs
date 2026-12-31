//! Private proof for configured-service ordinary exact owner GET paths.
//! Metadata plus existing verified owner-bound conversation reads. No public receiver, other target, or fallback principal.
//! The request proof is minted by actual verification, not by caller identity,
//! inferred scope, or lack of a refusal.
use super::{NativeReadReply, NativeReadRuntimeHandle, VerifiedRawReadFact};
use crate::{
    auth_startup_config::{EmptyInboundRegistrationWitness, SelectedAuthStartup},
    configured_auth_match::ProxyRouteEligibility,
    configured_owner_principal::VerifiedConfiguredOwner,
    http_credential_dispatch::ObservedHttpCredential,
    owner_read_router::{decoded_conversation_id, is_analysis_policy_path},
    principal_resolution::{PrincipalOrigin, ResolvedPrincipal},
    private_read_target::{decode_path, parse_read_target, ParsedReadTarget},
    verified_read_admission::{VerifiedCapabilityMask, VerifiedOwnerTarget, VerifiedReadDecision},
    AdmittedOwner, ReadStore,
};
use serde_json::json;

/// Closed origin-form metadata and conversation resource targets. Resource
/// reads bind ordered query pairs, never a caller-selected owner.
#[derive(Clone, Copy, Eq, PartialEq)]
enum ConfiguredMetadataTarget {
    Reading,
    Ai,
    Capabilities,
    Send,
    Context,
    ConnectionPrincipal,
    IncomingWebhookStatus,
    Conversations,
    ConversationSearch,
    SearchSettings,
    SearchIndex,
    AnalysisPolicy,
    ConversationSecretary,
    WorkspaceEvents,
    WorkspaceClaimLog,
    AutoReplyRules,
    WorkspacePreflight,
    Inbox,
    SourceCursor,
    Accounts,
    SecretaryJob,
    SecretaryJobs,
    Runtime,
}

impl ConfiguredMetadataTarget {
    fn from_raw(raw_target: &str) -> Option<Self> {
        match raw_target {
            "/v1/preferences/reading" => Some(Self::Reading),
            "/v1/preferences/ai" => Some(Self::Ai),
            "/v1/preferences/capabilities" => Some(Self::Capabilities),
            "/v1/preferences/send" => Some(Self::Send),
            "/v1/preferences/context" => Some(Self::Context),
            "/v1/connection-principal" => Some(Self::ConnectionPrincipal),
            "/v1/webhooks/incoming" => Some(Self::IncomingWebhookStatus),
            "/v1/conversations" => Some(Self::Conversations),
            "/v1/search" => Some(Self::ConversationSearch),
            "/v1/search/settings" => Some(Self::SearchSettings),
            "/v1/search/index" => Some(Self::SearchIndex),
            "/v1/workspace/events" => Some(Self::WorkspaceEvents),
            "/v1/inbox" => Some(Self::Inbox),
            "/v1/auto-replies" => Some(Self::AutoReplyRules),
            "/v1/accounts" => Some(Self::Accounts),
            "/v1/runtime" => Some(Self::Runtime),
            "/v1/workspace/secretary/deep-jobs" => Some(Self::SecretaryJobs),
            _ if raw_target.starts_with("/v1/conversations?") => Some(Self::Conversations),
            _ if raw_target.starts_with("/v1/search?") => Some(Self::ConversationSearch),
            _ if raw_target.starts_with("/v1/workspace/events?") => Some(Self::WorkspaceEvents),
            _ if raw_target.starts_with("/v1/workspace/claims/") => Some(Self::WorkspaceClaimLog),
            _ if raw_target.starts_with("/v1/workspace/preflight/") => Some(Self::WorkspacePreflight),
            _ if raw_target.starts_with("/v1/inbox?") => Some(Self::Inbox),
            _ if raw_target.starts_with("/v1/auto-replies?") => Some(Self::AutoReplyRules),
            _ if raw_target.starts_with("/v1/source-cursors/") => Some(Self::SourceCursor),
            _ if raw_target.starts_with("/v1/accounts?") => Some(Self::Accounts),
            _ if raw_target.starts_with("/v1/runtime?") => Some(Self::Runtime),
            _ if raw_target.starts_with("/v1/workspace/secretary/deep-jobs?") => {
                Some(Self::SecretaryJobs)
            }
            _ if raw_target.starts_with("/v1/workspace/secretary/deep-jobs/") => {
                Some(Self::SecretaryJob)
            }
            _ if is_conversation_secretary_path(raw_target.split('?').next().unwrap_or(raw_target)) => Some(Self::ConversationSecretary),
            _ if is_analysis_policy_path(raw_target.split('?').next().unwrap_or(raw_target)) => {
                Some(Self::AnalysisPolicy)
            }
            _ => None,
        }
    }

    fn raw_target(self) -> &'static str {
        match self {
            Self::Reading => "/v1/preferences/reading",
            Self::Ai => "/v1/preferences/ai",
            Self::Capabilities => "/v1/preferences/capabilities",
            Self::Send => "/v1/preferences/send",
            Self::Context => "/v1/preferences/context",
            Self::ConnectionPrincipal => "/v1/connection-principal",
            Self::IncomingWebhookStatus => "/v1/webhooks/incoming",
            Self::Conversations => "/v1/conversations",
            Self::ConversationSearch => "/v1/search",
            Self::SearchSettings => "/v1/search/settings",
            Self::SearchIndex => "/v1/search/index",
            Self::WorkspaceEvents => "/v1/workspace/events",
            Self::WorkspaceClaimLog => "/v1/workspace/claims/",
            Self::WorkspacePreflight => "/v1/workspace/preflight/",
            Self::Inbox => "/v1/inbox",
            Self::AutoReplyRules => "/v1/auto-replies",
            Self::SourceCursor => "/v1/source-cursors/",
            Self::Accounts => "/v1/accounts",
            Self::Runtime => "/v1/runtime",
            Self::SecretaryJob => "/v1/workspace/secretary/deep-jobs/",
            Self::SecretaryJobs => "/v1/workspace/secretary/deep-jobs",
            // Dynamic paths are checked by the existing classifier first.
            Self::AnalysisPolicy => "/analysis-policy",
            Self::ConversationSecretary => "/secretary",
        }
    }

    fn matches_raw(self, raw_target: &str, parsed: &ParsedReadTarget<'_>) -> bool {
        if matches!(
            self,
            Self::SecretaryJob | Self::WorkspaceClaimLog | Self::WorkspacePreflight | Self::SourceCursor
        ) {
            return parsed.path.starts_with(self.raw_target());
        }
        if self == Self::ConversationSecretary { return is_conversation_secretary_path(parsed.path); }
        if self == Self::AnalysisPolicy {
            return is_analysis_policy_path(parsed.path);
        }
        if parsed.path != self.raw_target() {
            return false;
        }
        // Legacy list consumes the parsed query under the verified owner.
        // All other metadata still requires a literal, query-free target.
        matches!(
            self,
            Self::Conversations
                | Self::ConversationSearch
                | Self::WorkspaceEvents
                | Self::Inbox
                | Self::AutoReplyRules
                | Self::Accounts
                | Self::SecretaryJobs
                | Self::Runtime
        ) || (raw_target == self.raw_target() && parsed.decoded_query.is_empty())
    }

    fn verified_owner_target<'r>(
        self,
        query: &'r [(&'r str, &'r str)],
    ) -> Option<VerifiedOwnerTarget<'r>> {
        match self {
            Self::Reading => Some(VerifiedOwnerTarget::ReadingPreference { query: &[] }),
            Self::Ai => Some(VerifiedOwnerTarget::AiPreference { query: &[] }),
            Self::Capabilities => Some(VerifiedOwnerTarget::CapabilityPreferences { query: &[] }),
            Self::Send => Some(VerifiedOwnerTarget::SendPreference { query: &[] }),
            Self::Context => Some(VerifiedOwnerTarget::ContextPreference { query: &[] }),
            Self::Conversations => Some(VerifiedOwnerTarget::Conversations { query }),
            // Legacy visible account metadata uses the exact verified read/send/download mask.
            // Query pairs cannot select another owner or obtain credential facts.
            Self::Accounts => Some(VerifiedOwnerTarget::Accounts { query }),
            // Legacy release display is authenticated but not a content
            // read or readiness proof. The raw fact still binds the exact
            // request; no query field can select or modify release identity.
            Self::Runtime => Some(VerifiedOwnerTarget::Runtime),
            Self::ConnectionPrincipal
            | Self::ConversationSearch
            | Self::SearchSettings
            | Self::SearchIndex
            | Self::IncomingWebhookStatus
            | Self::AnalysisPolicy
            | Self::ConversationSecretary
            | Self::WorkspaceEvents
            | Self::WorkspaceClaimLog
            | Self::WorkspacePreflight
            | Self::Inbox
            | Self::AutoReplyRules
            | Self::SourceCursor
            | Self::SecretaryJob
            | Self::SecretaryJobs => None,
        }
    }
}

// The opt-in raw transport accepts only explicitly reviewed targets. Context
// uses the existing same-store owner proof and retained public startup labels;
// no model call, credential projection or new readiness signal.
#[cfg(feature = "raw-http-transport")]
pub(super) fn configured_metadata_target_supported(raw_target: &str) -> bool {
    match ConfiguredMetadataTarget::from_raw(raw_target) {
        Some(
            ConfiguredMetadataTarget::Reading
            | ConfiguredMetadataTarget::Ai
            | ConfiguredMetadataTarget::Capabilities
            | ConfiguredMetadataTarget::Send
            | ConfiguredMetadataTarget::Context
            | ConfiguredMetadataTarget::ConnectionPrincipal
            | ConfiguredMetadataTarget::IncomingWebhookStatus
            | ConfiguredMetadataTarget::Conversations
            | ConfiguredMetadataTarget::ConversationSearch
            | ConfiguredMetadataTarget::SearchSettings
            | ConfiguredMetadataTarget::SearchIndex
            | ConfiguredMetadataTarget::AnalysisPolicy
            | ConfiguredMetadataTarget::ConversationSecretary
            | ConfiguredMetadataTarget::WorkspaceEvents
            | ConfiguredMetadataTarget::WorkspaceClaimLog
            | ConfiguredMetadataTarget::WorkspacePreflight
            | ConfiguredMetadataTarget::Inbox
            | ConfiguredMetadataTarget::AutoReplyRules
            | ConfiguredMetadataTarget::SourceCursor
            | ConfiguredMetadataTarget::Accounts
            | ConfiguredMetadataTarget::SecretaryJob
            | ConfiguredMetadataTarget::SecretaryJobs
            | ConfiguredMetadataTarget::Runtime,
        ) => true,
        None => false,
    }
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

    fn finish_private_configured_metadata(
        &self,
        bound: BoundConfiguredMetadata<'_, '_>,
        wire_context: bool,
    ) -> Result<ConfiguredMetadataResult, NativeReadReply> {
        if wire_context && bound.target != ConfiguredMetadataTarget::Context {
            return Err(forbidden());
        }
        if !std::ptr::eq(self, bound.runtime)
            || !bound.target.matches_raw(bound.raw_target, &bound.parsed)
        {
            return Err(forbidden());
        }
        if !bound.inbound.proves_no_inbound_match_for(bound.policy) {
            return Err(unavailable());
        }
        let store = self.service.store();
        let outer = configured_receipt(&bound.outer)?;
        let inner = configured_receipt(&bound.inner)?;
        let capabilities = current_capabilities(store, inner)?;
        if capabilities != bound.capabilities {
            return Err(unavailable());
        }
        let outer_facts = outer.current_identity(store).map_err(|_| unavailable())?;
        let inner_facts = inner.current_identity(store).map_err(|_| unavailable())?;
        if outer_facts != inner_facts || inner_facts.role() != "owner" {
            return Err(unavailable());
        }

        // Legacy _principal() returns store.owner() for the configured
        // bearer, and store.owner() constructs service_account=True.
        // Self-display reports this exact verified identity but cannot
        // manage connections, irrespective of the observed read setting.
        // It never constructs an admitted resource-owner capability.
        if bound.target==ConfiguredMetadataTarget::AutoReplyRules {
            // Existing personal-login-only settings surface; a configured
            // service identity receives the legacy refusal even if read is on.
            return Ok(NativeReadReply{status:403,body:json!({"error":"personal_login_required"})}.into());
        }
        if bound.target == ConfiguredMetadataTarget::ConnectionPrincipal {
            return Ok(NativeReadReply {
                status: 200,
                body: json!({
                    "user_id": inner_facts.user_id(),
                    "username": inner_facts.username(),
                    "can_manage": false,
                }),
            }
            .into());
        }

        // Legacy configured owner may read only their own incoming webhook
        // settings display independently of the resource read capability.
        // Consume an exact self-metadata receipt, not AdmittedOwner or a
        // manufactured ReadCapabilityFact. The existing read-gated webhook
        // helper remains independently protected.
        if bound.target == ConfiguredMetadataTarget::IncomingWebhookStatus {
            let body = store
                .configured_incoming_webhook_status(ConfiguredWebhookMetadataReceipt {
                    store,
                    outer,
                    inner,
                })
                .map_err(|_| unavailable())?;
            return Ok(NativeReadReply { status: 200, body }.into());
        }

        if bound.target == ConfiguredMetadataTarget::SourceCursor {
            use crate::cursor_reads::ConfiguredCursorReadError;
            let response = match store.configured_source_cursor_metadata(
                ConfiguredSourceCursorReceipt {
                    store,
                    outer,
                    inner,
                    capabilities: &capabilities,
                    raw_target: bound.raw_target,
                },
            ) {
                Ok(body) => NativeReadReply { status: 200, body },
                Err(ConfiguredCursorReadError::SourceRequired) => NativeReadReply {
                    status: 400,
                    body: json!({"error":"source is required"}),
                },
                Err(ConfiguredCursorReadError::Unavailable) => unavailable(),
            };
            return Ok(response.into());
        }

        // Positive same-store configured verification, observed capability
        // facts, and exact preference target are required before creating
        // the existing crate-private admitted owner. No self-display or
        // other route can reuse that target or substitute owner/mask.
        let owner = AdmittedOwner::from_admission(inner_facts.user_id()).ok_or_else(unavailable)?;
        // Unlike a general direct owner, the verified configured service
        // bearer is precisely the legacy service-account principal. Consume
        // only its retained immutable detail target here; the generic owner
        // router has no service-account fact and cannot mint this authority.
        if bound.target == ConfiguredMetadataTarget::SecretaryJob {
            use crate::secretary_store_read::SecretaryReadError;
            if !capabilities.read {
                return Ok(NativeReadReply {
                    status: 403,
                    body: json!({"error":"read_capability_disabled"}),
                }
                .into());
            }
            // Legacy parse_qs ignores blank entries. Nonblank query values
            // are refused before selecting the once-unquoted job ID.
            if bound
                .parsed
                .decoded_query
                .iter()
                .any(|(_, value)| !value.is_empty())
            {
                return Ok(NativeReadReply {
                    status: 400,
                    body: json!({"error":"invalid secretary job query"}),
                }
                .into());
            }
            let raw_id = bound
                .parsed
                .path
                .strip_prefix(bound.target.raw_target())
                .ok_or_else(forbidden)?;
            let job_id = decode_path(raw_id);
            let reply = match store.secretary_job(&owner, &job_id) {
                Ok(job) => NativeReadReply {
                    status: 200,
                    body: json!({"job":job}),
                },
                Err(SecretaryReadError::InvalidJobId) => NativeReadReply {
                    status: 400,
                    body: json!({"error":"invalid secretary job id"}),
                },
                Err(SecretaryReadError::NotFound) => NativeReadReply {
                    status: 404,
                    body: json!({"error":"secretary job not found"}),
                },
                Err(_) => unavailable(),
            };
            return Ok(reply.into());
        }
        // The existing service-only list shares the configured receipt (not
        // direct-user or delegated authority). Retain legacy parse_qs blank
        // handling, singleton recognized fields, and validation ordering.
        if bound.target == ConfiguredMetadataTarget::SecretaryJobs {
            use crate::{
                read_contract::parse_bounded_python_integer,
                secretary_store_read::SecretaryReadError,
            };
            if !capabilities.read {
                return Ok(NativeReadReply {
                    status: 403,
                    body: json!({"error":"read_capability_disabled"}),
                }
                .into());
            }
            let (mut status, mut limit) = (None, None);
            let invalid_query = || NativeReadReply {
                status: 400,
                body: json!({"error":"invalid secretary job query"}),
            };
            let pairs = bound.parsed.query_pairs();
            for (key, value) in pairs {
                if value.is_empty() {
                    continue;
                }
                let slot = match key {
                    "status" => &mut status,
                    "limit" => &mut limit,
                    _ => return Ok(invalid_query().into()),
                };
                if slot.replace(value).is_some() {
                    return Ok(invalid_query().into());
                }
            }
            // Legacy converts int() before calling the store, where status
            // is validated before its bounded limit. Saturation preserves
            // that ordering without allocating an arbitrary big integer.
            let limit = match parse_bounded_python_integer(limit.unwrap_or("20")) {
                Ok(value) => value,
                Err(error) => {
                    return Ok(NativeReadReply {
                        status: error.status,
                        body: json!({"error":error.error}),
                    }
                    .into())
                }
            };
            return Ok(
                match store.secretary_jobs(&owner, status.unwrap_or("accepted"), limit) {
                    Ok(jobs) => NativeReadReply {
                        status: 200,
                        body: json!({"jobs":jobs}),
                    },
                    Err(SecretaryReadError::InvalidStatus) => NativeReadReply {
                        status: 400,
                        body: json!({"error":"unsupported secretary job status"}),
                    },
                    Err(SecretaryReadError::InvalidLimit) => NativeReadReply {
                        status: 400,
                        body: json!({"error":"secretary job limit must be between 1 and 100"}),
                    },
                    Err(_) => unavailable(),
                }
                .into(),
            );
        }
        if matches!(
            bound.target,
            ConfiguredMetadataTarget::WorkspaceClaimLog
                | ConfiguredMetadataTarget::WorkspacePreflight
                | ConfiguredMetadataTarget::Inbox
        ) {
            use crate::{
                read_contract::{legacy_http_inbox_channel, parse_claim_event_path, parse_preflight_event_path},
                workspace_chat_policy::ReadCapabilityFact,
            };
            // Legacy rejects disabled read before parsing the event. Query
            // pairs do not select an owner; the verified configured owner
            // remains bound to the exact raw target and this opened store.
            if !capabilities.read {
                return Ok(NativeReadReply {
                    status: 403,
                    body: json!({"error":if bound.target == ConfiguredMetadataTarget::WorkspacePreflight {
                        "service account with read capability required"
                    } else { "read_capability_disabled" }}),
                }
                .into());
            }
            // The claim handler's error ordering stays unchanged. Inbox
            // has no integer selector and only its exact parsed channel.
            let event_seq = if bound.target != ConfiguredMetadataTarget::Inbox {
                let selection = if bound.target == ConfiguredMetadataTarget::WorkspacePreflight {
                    parse_preflight_event_path(bound.parsed.path)
                } else {
                    parse_claim_event_path(bound.parsed.path)
                };
                match selection {
                    Ok(value) => Some(value),
                    Err(err) => {
                        return Ok(NativeReadReply {
                            status: err.status,
                            body: json!({"error":err.error}),
                        }
                        .into())
                    }
                }
            } else {
                None
            };
            let snapshot = store
                .connection
                .unchecked_transaction()
                .map_err(|_| unavailable())?;
            // Retain the same verified owner and permissions inside the
            // actual transaction that supplies the claim and log.
            let snapshot_caps = store
                .configured_capabilities_in_snapshot(inner, &snapshot)
                .map_err(|_| unavailable())?;
            if !snapshot_caps.read()
                || snapshot_caps.subscribe() != capabilities.subscribe
                || snapshot_caps.send() != capabilities.send
                || snapshot_caps.download() != capabilities.download
                || outer.current_identity(store).map_err(|_| unavailable())? != inner_facts
                || inner.current_identity(store).map_err(|_| unavailable())? != inner_facts
            {
                return Err(unavailable());
            }
            let Some(event_seq) = event_seq else {
                let query = bound.parsed.query_pairs();
                let body = store
                    .owner_configured_http_inbox_in_snapshot(
                        &owner,
                        ReadCapabilityFact::Enabled,
                        legacy_http_inbox_channel(&query),
                        &snapshot,
                    )
                    .map_err(|_| unavailable())?;
                snapshot.commit().map_err(|_| unavailable())?;
                return Ok(NativeReadReply { status: 200, body }.into());
            };
            if bound.target == ConfiguredMetadataTarget::WorkspacePreflight {
                let body = store.configured_automatic_preflight_in_snapshot(
                    &owner, event_seq, ReadCapabilityFact::Enabled, &snapshot,
                ).map_err(|_| unavailable())?;
                snapshot.commit().map_err(|_| unavailable())?;
                return Ok(NativeReadReply { status: 200, body }.into());
            }
            let reply=claim_log_rest_reply(&owner,event_seq,&snapshot)?;
            snapshot.commit().map_err(|_| unavailable())?;
            return Ok(reply.into());
        }
        self.finish_generic_owner_metadata(&owner,&capabilities,bound.raw_target,&bound.parsed,bound.target,wire_context)
    }

    fn finish_generic_owner_metadata(
        &self,owner:&AdmittedOwner<'_>,capabilities:&ObservedMetadataCapabilities,
        raw_target:&str,parsed:&ParsedReadTarget<'_>,selected_target:ConfiguredMetadataTarget,
        wire_context:bool,
    )->Result<ConfiguredMetadataResult,NativeReadReply> {
        if matches!(selected_target,ConfiguredMetadataTarget::SearchSettings|ConfiguredMetadataTarget::SearchIndex){
            if !capabilities.read{return Ok(NativeReadReply{status:403,body:json!({"error":"read_capability_disabled"})}.into());}
            let body=super::configured_search_admission::direct_search_public_metadata(self.service.store(),owner,selected_target==ConfiguredMetadataTarget::SearchIndex)?;
            return Ok(NativeReadReply{status:200,body}.into());
        }
        if selected_target==ConfiguredMetadataTarget::ConversationSearch {
            if !capabilities.read {
                return Ok(NativeReadReply{status:403,body:json!({"error":"read_capability_disabled"})}.into());
            }
            let query=parsed.query_pairs();
            if query.iter().find(|(k,v)|*k=="scope"&&!v.is_empty()).map(|(_,v)|*v)==Some("message"){
                let body=super::configured_search_admission::direct_exact_http_message_search(self.service.store(),&self.search_text_coverage_cache,owner,
                    VerifiedCapabilityMask{read:capabilities.read,send:capabilities.send,download:capabilities.download},&query)?;
                return Ok(NativeReadReply{status:200,body}.into());
            }
            let opts=match crate::conversation_search_exact::parse_options(&query){
                Ok(opts)=>opts,
                Err(error)=>{let (status,error)=error.reply();return Ok(NativeReadReply{status,body:json!({"error":error})}.into());}
            };
            let store=self.service.store();
            let snapshot=store.connection.unchecked_transaction().map_err(|_|unavailable())?;
            let current=crate::owner_read_router::observed_direct_capabilities(&snapshot,owner.user_id()).map_err(|_|unavailable())?;
            if !current.read()||current.download()!=capabilities.download{return Err(unavailable());}
            let body=match crate::conversation_search_exact::search_in_snapshot(&snapshot,owner,&opts,capabilities.download){
                Ok(body)=>body,
                Err(error)=>{let (status,error)=error.reply();return Ok(NativeReadReply{status,body:json!({"error":error})}.into());}
            };
            snapshot.commit().map_err(|_|unavailable())?;
            return Ok(NativeReadReply{status:200,body}.into());
        }
        if selected_target==ConfiguredMetadataTarget::ConversationSecretary {
            let store=self.service.store();
            let snapshot=store.connection.unchecked_transaction().map_err(|_|unavailable())?;
            let role:String=snapshot.query_row(
                "SELECT role FROM main.users WHERE id=?1 COLLATE BINARY",[owner.user_id()],|r|r.get(0),
            ).map_err(|_|unavailable())?;
            // Legacy checks owner role before read or conversation lookup.
            if role!="owner" {return Ok(NativeReadReply{status:403,body:json!({"error":"owner required"})}.into());}
            if !capabilities.read {return Ok(NativeReadReply{status:403,body:json!({"error":"read_capability_disabled"})}.into());}
            if !crate::owner_read_router::observed_direct_capabilities(&snapshot,owner.user_id())
                .map_err(|_|unavailable())?.read(){return Err(unavailable());}
            let id=decoded_conversation_id(parsed.path,"/secretary").ok_or_else(unavailable)?;
            let reply=secretary_overview_reply(owner,&id,&snapshot)?;
            snapshot.commit().map_err(|_|unavailable())?;
            return Ok(reply.into());
        }
        if selected_target==ConfiguredMetadataTarget::AutoReplyRules {
            // Direct stored/web principal already admitted by the actual
            // staged REST verifier. Legacy does not add a resource read gate
            // for this personal settings list.
            let store=self.service.store();
            let snapshot=store.connection.unchecked_transaction().map_err(|_|unavailable())?;
            let body=crate::auto_reply_schema::auto_reply_rules_in_snapshot(&snapshot,owner)
                .map_err(|_|unavailable())?;
            snapshot.commit().map_err(|_|unavailable())?;
            return Ok(NativeReadReply{status:200,body}.into());
        }
        if selected_target==ConfiguredMetadataTarget::Inbox {
            if !capabilities.read {
                return Ok(NativeReadReply{status:403,body:json!({"error":"read_capability_disabled"})}.into());
            }
            let store=self.service.store();
            let snapshot=store.connection.unchecked_transaction().map_err(|_|unavailable())?;
            if !crate::owner_read_router::observed_direct_capabilities(&snapshot,owner.user_id())
                .map_err(|_|unavailable())?.read(){return Err(unavailable());}
            let query=parsed.query_pairs();
            // The one existing ordinary HTTP engine, not MCP inbox reply
            // associations or its normalized source/limit. Preserve the
            // first case-sensitive parsed channel and fixed legacy page.
            use crate::{read_contract::legacy_http_inbox_channel,workspace_chat_policy::ReadCapabilityFact};
            let body=store.owner_configured_http_inbox_in_snapshot(
                owner,ReadCapabilityFact::Enabled,legacy_http_inbox_channel(&query),&snapshot,
            ).map_err(|_|unavailable())?;
            snapshot.commit().map_err(|_|unavailable())?;
            return Ok(NativeReadReply{status:200,body}.into());
        }
        if selected_target==ConfiguredMetadataTarget::WorkspaceClaimLog {
            // The activated direct REST resolver already observed the real
            // stored bearer/web session pair and exact path restriction. This
            // snapshot retains its owner; no query field can select another.
            if !capabilities.read {
                return Ok(NativeReadReply{status:403,body:json!({"error":"read_capability_disabled"})}.into());
            }
            let event_seq=match crate::read_contract::parse_claim_event_path(parsed.path) {
                Ok(seq)=>seq,
                Err(err)=>return Ok(NativeReadReply{status:err.status,body:json!({"error":err.error})}.into()),
            };
            let store=self.service.store();
            let snapshot=store.connection.unchecked_transaction().map_err(|_|unavailable())?;
            if !crate::owner_read_router::observed_direct_capabilities(&snapshot,owner.user_id())
                .map_err(|_|unavailable())?.read(){return Err(unavailable());}
            let reply=claim_log_rest_reply(owner,event_seq,&snapshot)?;
            snapshot.commit().map_err(|_|unavailable())?;
            return Ok(reply.into());
        }
        // The resource decision carries the exact immutable decoded selection
        // from the original authenticated raw target. The concrete dispatcher
        // independently decodes that target and compares the same pairs
        // before requiring read capability and querying this owner.
        let query = parsed.query_pairs();
        // Legacy checks read before selecting or decoding a conversation.
        // Bind exactly the same once-decoded ID and ordered query to the
        // retained request; the existing router rechecks both selections.
        let decoded_conversation =
            if selected_target == ConfiguredMetadataTarget::AnalysisPolicy && capabilities.read {
                decoded_conversation_id(parsed.path, "/analysis-policy")
            } else {
                None
            };
        let target = if selected_target == ConfiguredMetadataTarget::AnalysisPolicy {
            VerifiedOwnerTarget::AnalysisPolicy {
                raw_path: parsed.path,
                decoded_conversation: decoded_conversation.as_deref(),
                query: &query,
            }
        } else if selected_target == ConfiguredMetadataTarget::WorkspaceEvents {
            // The existing owner-wide event handler independently compares
            // this immutable raw target and query before its bounded read.
            VerifiedOwnerTarget::WorkspaceEvents {
                raw_target: raw_target,
                query: &query,
            }
        } else {
            selected_target
                .verified_owner_target(&query)
                .ok_or_else(forbidden)?
        };
        let fact = VerifiedRawReadFact::from_existing_authority(
            "GET",
            raw_target,
            VerifiedReadDecision::DirectOwner {
                owner,
                capabilities: VerifiedCapabilityMask {
                    read: capabilities.read,
                    send: capabilities.send,
                    download: capabilities.download,
                },
                target,
            },
        );
        if wire_context {
            return self
                .service
                .serve_context_wire("GET", raw_target, fact)
                .map(ConfiguredMetadataResult::ContextWire)
                .map_err(|reply| match reply {
                    super::OwnerGetReply::Handled { status, body } => {
                        NativeReadReply { status, body }
                    }
                    super::OwnerGetReply::Unhandled => unavailable(),
                });
        }
        let reply = self.serve_verified(Some(self.bind_verified_request(fact)));
        Ok(reply.into())
    }
}

/// Exact legacy claim/log-only REST detail shared by configured and actual
/// direct stored/web principal paths after their independent read admission.
fn claim_log_rest_reply(owner:&AdmittedOwner<'_>,event_seq:i64,snapshot:&rusqlite::Transaction<'_>)->Result<NativeReadReply,NativeReadReply>{
    use crate::{ReadStore,workspace_chat_policy::ReadCapabilityFact,
        workspace_chat_policy_reader::claim_log::ClaimLogReadError,
        workspace_claims_base_schema::validate_workspace_claims_read_snapshot};
    validate_workspace_claims_read_snapshot(snapshot).map_err(|_|unavailable())?;
    match ReadStore::workspace_claim_log_read_in_snapshot(owner,event_seq,ReadCapabilityFact::Enabled,snapshot){
        Ok(body)=>Ok(NativeReadReply{status:200,body:json!({"claim":body["claim"],"log":body["log"]})}),
        Err(ClaimLogReadError::ClaimNotFound)=>Ok(NativeReadReply{status:404,body:json!({"error":"'workspace claim not found'"})}),
        Err(_)=>Err(unavailable()),
    }
}

// Unactivated single-call composition; existing verification stays unchanged.
#[allow(dead_code)]
#[path = "read_combined_configured_dispatch.rs"]
mod combined_dispatch;


#[path="read_staged_direct_metadata.rs"]
mod staged_direct_metadata;

#[cfg(test)]
mod claim_log_rest_tests{
    use super::*;
    #[test]
    fn exact_rest_claim_log_detail_owner_and_order_no_token(){
        let mut db=rusqlite::Connection::open_in_memory().unwrap();
        let mut tx=db.transaction().unwrap();
        crate::workspace_claims_base_schema::stage_workspace_claims_base(&mut tx).unwrap();
        tx.execute_batch("INSERT INTO workspace_claims VALUES('owner',7,'worker','secret-hash','done',20,1,1,20,20,NULL),('foreign',8,'foreign','hidden','done',20,1,1,20,20,NULL);INSERT INTO workspace_claim_log VALUES(2,'owner',7,'worker','completed',20,NULL),(1,'owner',7,'worker','claimed',1,NULL),(3,'foreign',7,'foreign','claimed',2,NULL);").unwrap();
        let owner=AdmittedOwner::from_admission("owner").unwrap();
        let reply=claim_log_rest_reply(&owner,7,&tx).unwrap_or_else(|_|panic!("exact REST detail"));
        assert_eq!(reply.status,200);
        assert!(reply.body.get("ok").is_none());
        assert_eq!(reply.body["log"].as_array().unwrap().len(),2);
        assert_eq!(reply.body["log"][0]["id"],1);
        assert_eq!(reply.body["log"][1]["id"],2);
        assert!(!reply.body.to_string().contains("secret-hash"));
        assert_eq!(claim_log_rest_reply(&owner,8,&tx).unwrap_or_else(|_|panic!("not found reply")).status,404);
        tx.rollback().unwrap();
    }
}


fn is_conversation_secretary_path(path:&str)->bool{
    path.starts_with("/v1/conversations/") && path.ends_with("/secretary")
}
fn secretary_overview_reply(owner:&AdmittedOwner<'_>,id:&str,snapshot:&rusqlite::Transaction<'_>)->Result<NativeReadReply,NativeReadReply>{
    use crate::secretary_store_read::overview::{secretary_overview,OverviewError};
    match secretary_overview(snapshot,owner,id) {
        Ok(body)=>Ok(NativeReadReply{status:200,body}),
        Err(OverviewError::NotFound)=>Ok(NativeReadReply{status:404,body:json!({"error":"'conversation not found'"})}),
        Err(OverviewError::DraftNotFound)=>Ok(NativeReadReply{status:404,body:json!({"error":"'draft not found'"})}),
        Err(_)=>Err(unavailable()),
    }
}

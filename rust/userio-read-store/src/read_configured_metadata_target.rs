//! Exact existing metadata route classifier, separate from credential
//! verification and response dispatch. This module selects no owner/grant.
use super::is_conversation_secretary_path;
use crate::{
    owner_read_router::is_analysis_policy_path, private_read_target::ParsedReadTarget,
    verified_read_admission::VerifiedOwnerTarget,
};

/// Closed origin-form metadata and conversation resource targets. Resource
/// reads bind ordered query pairs, never a caller-selected owner.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum ConfiguredMetadataTarget {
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
    ProfileShares,
    DiagnosticChat,
    SourceUploadStatus,
    WorkspacePreflight,
    Inbox,
    SourceCursor,
    Accounts,
    SecretaryJob,
    SecretaryJobs,
    Runtime,
    PersonalTokens,
}

impl ConfiguredMetadataTarget {
    pub(super) fn from_raw(raw_target: &str) -> Option<Self> {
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
            "/v1/profile-shares" => Some(Self::ProfileShares),
            "/v1/diagnostic/chat" => Some(Self::DiagnosticChat),
            "/v1/accounts" => Some(Self::Accounts),
            "/v1/runtime" => Some(Self::Runtime),
            "/v1/personal-tokens" => Some(Self::PersonalTokens),
            "/v1/workspace/secretary/deep-jobs" => Some(Self::SecretaryJobs),
            _ if raw_target.starts_with("/v1/conversations?") => Some(Self::Conversations),
            _ if raw_target.starts_with("/v1/search?") => Some(Self::ConversationSearch),
            _ if raw_target.starts_with("/v1/workspace/events?") => Some(Self::WorkspaceEvents),
            _ if raw_target.starts_with("/v1/workspace/claims/") => Some(Self::WorkspaceClaimLog),
            _ if raw_target.starts_with("/v1/workspace/preflight/") => {
                Some(Self::WorkspacePreflight)
            }
            _ if raw_target.starts_with("/v1/inbox?") => Some(Self::Inbox),
            _ if raw_target.starts_with("/v1/auto-replies?") => Some(Self::AutoReplyRules),
            _ if raw_target.starts_with("/v1/profile-shares?") => Some(Self::ProfileShares),
            _ if raw_target.starts_with("/v1/diagnostic/chat?") => Some(Self::DiagnosticChat),
            _ if raw_target.starts_with("/v1/source-cursors/") => Some(Self::SourceCursor),
            _ if raw_target.starts_with("/v1/accounts?") => Some(Self::Accounts),
            _ if raw_target.starts_with("/v1/runtime?") => Some(Self::Runtime),
            _ if raw_target.starts_with("/v1/personal-tokens?") => Some(Self::PersonalTokens),
            _ if raw_target.starts_with("/v1/workspace/secretary/deep-jobs?") => {
                Some(Self::SecretaryJobs)
            }
            _ if raw_target.starts_with("/v1/workspace/secretary/deep-jobs/") => {
                Some(Self::SecretaryJob)
            }
            _ if is_source_upload_status_path(
                raw_target.split('?').next().unwrap_or(raw_target),
            ) =>
            {
                Some(Self::SourceUploadStatus)
            }
            _ if is_conversation_secretary_path(
                raw_target.split('?').next().unwrap_or(raw_target),
            ) =>
            {
                Some(Self::ConversationSecretary)
            }
            _ if is_analysis_policy_path(raw_target.split('?').next().unwrap_or(raw_target)) => {
                Some(Self::AnalysisPolicy)
            }
            _ => None,
        }
    }

    pub(super) fn raw_target(self) -> &'static str {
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
            Self::ProfileShares => "/v1/profile-shares",
            Self::DiagnosticChat => "/v1/diagnostic/chat",
            Self::SourceUploadStatus => "/uploads",
            Self::SourceCursor => "/v1/source-cursors/",
            Self::Accounts => "/v1/accounts",
            Self::Runtime => "/v1/runtime",
            Self::PersonalTokens => "/v1/personal-tokens",
            Self::SecretaryJob => "/v1/workspace/secretary/deep-jobs/",
            Self::SecretaryJobs => "/v1/workspace/secretary/deep-jobs",
            // Dynamic paths are checked by the existing classifier first.
            Self::AnalysisPolicy => "/analysis-policy",
            Self::ConversationSecretary => "/secretary",
        }
    }

    pub(super) fn matches_raw(self, raw_target: &str, parsed: &ParsedReadTarget<'_>) -> bool {
        if matches!(
            self,
            Self::SecretaryJob
                | Self::WorkspaceClaimLog
                | Self::WorkspacePreflight
                | Self::SourceCursor
        ) {
            return parsed.path.starts_with(self.raw_target());
        }
        if self == Self::SourceUploadStatus {
            return is_source_upload_status_path(parsed.path);
        }
        if self == Self::ConversationSecretary {
            return is_conversation_secretary_path(parsed.path);
        }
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
                | Self::ProfileShares
                | Self::DiagnosticChat
                | Self::Accounts
                | Self::SecretaryJobs
                | Self::Runtime
                | Self::PersonalTokens
        ) || (raw_target == self.raw_target() && parsed.decoded_query.is_empty())
    }

    pub(super) fn verified_owner_target<'r>(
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
            | Self::ProfileShares
            | Self::DiagnosticChat
            | Self::SourceUploadStatus
            | Self::SourceCursor
            | Self::SecretaryJob
            | Self::SecretaryJobs
            | Self::PersonalTokens => None,
        }
    }
}

// The opt-in raw transport accepts only explicitly reviewed targets. Context
// uses the existing same-store owner proof and retained public startup labels;
// no model call, credential projection or new readiness signal.
#[cfg(feature = "raw-http-transport")]
pub(super) fn supported(raw_target: &str) -> bool {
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
            | ConfiguredMetadataTarget::ProfileShares
            | ConfiguredMetadataTarget::DiagnosticChat
            | ConfiguredMetadataTarget::SourceUploadStatus
            | ConfiguredMetadataTarget::SourceCursor
            | ConfiguredMetadataTarget::Accounts
            | ConfiguredMetadataTarget::SecretaryJob
            | ConfiguredMetadataTarget::SecretaryJobs
            | ConfiguredMetadataTarget::Runtime
            | ConfiguredMetadataTarget::PersonalTokens,
        ) => true,
        None => false,
    }
}

fn is_source_upload_status_path(path: &str) -> bool {
    path.starts_with("/v1/conversations/") && path.ends_with("/uploads")
}

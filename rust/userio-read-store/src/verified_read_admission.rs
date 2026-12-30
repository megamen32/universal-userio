//! Internal adapter for an already verified direct owner decision. No header,
//! credential, request identity, policy lookup, or actual principal validator.
//! The existing authority boundary must supply the admission owner, capability
//! facts and request scope. It must not manufacture them from the request.

use crate::{
    owner_read_router::{
        owner_accounts_projection::AccountRouteAdmission, OwnerGetAdmission, OwnerGetReply,
    },
    owner_read_service::{OwnerReadAdmission, OwnerReadError, OwnerReadRequest},
    runtime_identity::{RuntimeMetadataAdmission, RuntimeMetadataDenied},
    AdmittedOwner,
};
use serde_json::json;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum VerifiedOuterRefusal {
    InboundScope,
    MeetingRecorderScope,
    MessengerScope,
    Unauthorized,
    ReadOnlyToken,
}

impl VerifiedOuterRefusal {
    fn reply(self) -> OwnerGetReply {
        let (status, error) = match self {
            Self::InboundScope => (403, "inbound_scope_denied"),
            Self::MeetingRecorderScope => (403, "meeting_recording_scope_only"),
            Self::MessengerScope => (403, "messenger_scope_only"),
            Self::Unauthorized => (401, "unauthorized"),
            Self::ReadOnlyToken => (403, "read_only_token"),
        };
        response(status, error)
    }
}

fn response(status: u16, error: &str) -> OwnerGetReply {
    OwnerGetReply::Handled {
        status,
        body: json!({"error":error}),
    }
}

/// Existing verified capability mask for this direct owner, not inferred from
/// the route. Accounts may disclose the existing *filtered* capabilities even
/// when read is disabled; the list and phone-history routes must refuse it.
#[derive(Clone, Copy)]
pub(crate) struct VerifiedCapabilityMask {
    pub(crate) read: bool,
    pub(crate) send: bool,
    pub(crate) download: bool,
}

/// Authority-bound scope for one immutable GET. Pairs are the same already
/// decoded pairs that the private route adapter will receive. Phone identity
/// comes from the authority's exact verified selection, not from this adapter.
/// Missing decoded identity does not admit a later well-formed phone read.
pub(crate) enum VerifiedOwnerTarget<'r> {
    Accounts {
        query: &'r [(&'r str, &'r str)],
    },
    ReadingPreference {
        query: &'r [(&'r str, &'r str)],
    },
    AiPreference {
        query: &'r [(&'r str, &'r str)],
    },
    SendPreference {
        query: &'r [(&'r str, &'r str)],
    },
    CapabilityPreferences {
        query: &'r [(&'r str, &'r str)],
    },
    ContextPreference {
        query: &'r [(&'r str, &'r str)],
    },
    Conversations {
        query: &'r [(&'r str, &'r str)],
    },
    WorkspaceEvents {
        raw_target: &'r str,
        query: &'r [(&'r str, &'r str)],
    },
    AnalysisPolicy {
        raw_path: &'r str,
        decoded_conversation: Option<&'r str>,
        query: &'r [(&'r str, &'r str)],
    },
    PhoneHistory {
        raw_path: &'r str,
        decoded_conversation: Option<&'r str>,
        query: &'r [(&'r str, &'r str)],
    },
    /// The existing runtime metadata GET has no query-dependent selection.
    Runtime,
}

/// Ordered outer refusal/result supplied by the unchanged principal boundary.
/// There is deliberately no constructor accepting user ids, raw credentials,
/// or booleans from a request, and no inferred/direct-owner fallback. Legacy
/// personal read-only, scoped service/share and proxy decisions are not yet
/// supported by this direct-owner adapter.
pub(crate) enum VerifiedReadDecision<'a, 'r> {
    Refused(VerifiedOuterRefusal),
    UnsupportedLegacy,
    Unavailable,
    DirectOwner {
        owner: &'a AdmittedOwner<'a>,
        capabilities: VerifiedCapabilityMask,
        target: VerifiedOwnerTarget<'r>,
    },
}

pub(crate) struct VerifiedReadAdmission<'a, 'r> {
    owner: &'a AdmittedOwner<'a>,
    capabilities: VerifiedCapabilityMask,
    target: VerifiedOwnerTarget<'r>,
}

impl<'a, 'r> VerifiedReadAdmission<'a, 'r> {
    /// An actual trusted validator is still required. This only consumes its
    /// already verified decision and never changes a refusal into an owner.
    pub(crate) fn from_verified(
        decision: VerifiedReadDecision<'a, 'r>,
    ) -> Result<Self, OwnerGetReply> {
        match decision {
            VerifiedReadDecision::Refused(reason) => Err(reason.reply()),
            VerifiedReadDecision::UnsupportedLegacy => Err(response(403, "forbidden")),
            VerifiedReadDecision::Unavailable => Err(response(503, "read service unavailable")),
            VerifiedReadDecision::DirectOwner {
                owner,
                capabilities,
                target,
            } => Ok(Self {
                owner,
                capabilities,
                target,
            }),
        }
    }

    /// Reuse the existing verified direct-owner/read-capability decision.
    /// No workspace admission can be inferred from path/query alone.
    pub(crate) fn admit_workspace_events(
        &self,
        raw_target: &str,
    ) -> Result<(&'a AdmittedOwner<'a>, &'r [(&'r str, &'r str)]), OwnerReadError> {
        let VerifiedOwnerTarget::WorkspaceEvents { raw_target: bound, query } = &self.target else {
            return Err(OwnerReadError::Denied);
        };
        if *bound != raw_target {
            return Err(OwnerReadError::Denied);
        }
        Ok((self.require_read()?, *query))
    }

    fn require_read(&self) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
        if self.capabilities.read {
            Ok(self.owner)
        } else {
            Err(OwnerReadError::ReadCapabilityDisabled)
        }
    }
}

impl<'a> OwnerGetAdmission<'a> for VerifiedReadAdmission<'a, '_> {
    fn admit_accounts_route(
        &self,
        query: &[(&str, &str)],
    ) -> Result<AccountRouteAdmission<'a>, OwnerReadError> {
        let VerifiedOwnerTarget::Accounts { query: bound } = &self.target else {
            return Err(OwnerReadError::Denied);
        };
        if *bound != query {
            return Err(OwnerReadError::Denied);
        }
        Ok(AccountRouteAdmission {
            owner: self.owner,
            read: self.capabilities.read,
            send: self.capabilities.send,
            download: self.capabilities.download,
            read_only: false, // Only verified direct owners, not legacy read-only.
        })
    }

    fn admit_reading_preference(
        &self,
        query: &[(&str, &str)],
    ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
        let VerifiedOwnerTarget::ReadingPreference { query: bound } = &self.target else {
            return Err(OwnerReadError::Denied);
        };
        if *bound != query {
            return Err(OwnerReadError::Denied);
        }
        // Match the existing owner's GET metadata contract: no read-content
        // capability is inferred or granted, even when it is disabled.
        Ok(self.owner)
    }

    fn admit_ai_preference(
        &self,
        query: &[(&str, &str)],
    ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
        let VerifiedOwnerTarget::AiPreference { query: bound } = &self.target else {
            return Err(OwnerReadError::Denied);
        };
        if *bound != query {
            return Err(OwnerReadError::Denied);
        }
        // Status metadata is independent of permission to read content or
        // invoke models. The exact existing authority decision is required.
        Ok(self.owner)
    }

    fn admit_send_preference(
        &self,
        query: &[(&str, &str)],
    ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
        let VerifiedOwnerTarget::SendPreference { query: bound } = &self.target else {
            return Err(OwnerReadError::Denied);
        };
        if *bound != query {
            return Err(OwnerReadError::Denied);
        }
        // Existing verified direct-owner metadata target only; the queried
        // setting cannot modify this fact or enable an actual send.
        Ok(self.owner)
    }

    fn admit_capability_preferences(
        &self,
        query: &[(&str, &str)],
    ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
        let VerifiedOwnerTarget::CapabilityPreferences { query: bound } = &self.target else {
            return Err(OwnerReadError::Denied);
        };
        if *bound != query {
            return Err(OwnerReadError::Denied);
        }
        // Display-only; never replace the immutable verified capability facts.
        Ok(self.owner)
    }

    fn admit_context_preference(
        &self,
        query: &[(&str, &str)],
    ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
        let VerifiedOwnerTarget::ContextPreference { query: bound } = &self.target else {
            return Err(OwnerReadError::Denied);
        };
        if *bound != query {
            return Err(OwnerReadError::Denied);
        }
        // Display-only metadata; neither store nor labels establish authority.
        Ok(self.owner)
    }

    fn admit_conversation_list(
        &self,
        query: &[(&str, &str)],
    ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
        let VerifiedOwnerTarget::Conversations { query: bound } = &self.target else {
            return Err(OwnerReadError::Denied);
        };
        if *bound != query {
            return Err(OwnerReadError::Denied);
        }
        self.require_read()
    }

    fn admit_analysis_policy_route(
        &self,
        raw_path: &str,
        query: &[(&str, &str)],
    ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
        let VerifiedOwnerTarget::AnalysisPolicy {
            raw_path: bound_path,
            query: bound,
            ..
        } = &self.target else {
            return Err(OwnerReadError::Denied);
        };
        if *bound_path != raw_path || *bound != query {
            return Err(OwnerReadError::Denied);
        }
        self.require_read()
    }

    fn admit_analysis_policy_selection(
        &self,
        raw_path: &str,
        decoded_id: &str,
        query: &[(&str, &str)],
    ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
        let VerifiedOwnerTarget::AnalysisPolicy {
            raw_path: bound_path,
            decoded_conversation: Some(bound_id),
            query: bound,
        } = &self.target else {
            return Err(OwnerReadError::Denied);
        };
        if *bound_path != raw_path || *bound_id != decoded_id || *bound != query {
            return Err(OwnerReadError::Denied);
        }
        self.require_read()
    }

    fn admit_phone_route(
        &self,
        raw_path: &str,
        query: &[(&str, &str)],
    ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
        let VerifiedOwnerTarget::PhoneHistory {
            raw_path: bound_path,
            query: bound,
            ..
        } = &self.target
        else {
            return Err(OwnerReadError::Denied);
        };
        if *bound_path != raw_path || *bound != query {
            return Err(OwnerReadError::Denied);
        }
        // The existing router performs this before attempting path/query parsing.
        self.require_read()
    }
}

impl<'a> OwnerReadAdmission<'a> for VerifiedReadAdmission<'a, '_> {
    fn admit_owner_read(
        &self,
        request: &OwnerReadRequest<'_>,
    ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
        // Only the exact second-level phone-history selection is in scope. This
        // does not turn a direct list/metadata result into a generic store grant.
        let VerifiedOwnerTarget::PhoneHistory {
            decoded_conversation: Some(bound_id),
            query: bound,
            ..
        } = &self.target
        else {
            return Err(OwnerReadError::Denied);
        };
        let OwnerReadRequest::PhoneHistory {
            conversation_id,
            decoded_query,
        } = request
        else {
            return Err(OwnerReadError::Denied);
        };
        if bound_id != conversation_id || bound != decoded_query {
            return Err(OwnerReadError::Denied);
        }
        self.require_read()
    }
}

impl RuntimeMetadataAdmission for VerifiedReadAdmission<'_, '_> {
    fn admit_runtime_metadata_get(
        &self,
        method: &str,
        path: &str,
    ) -> Result<(), RuntimeMetadataDenied> {
        if method == "GET"
            && path == "/v1/runtime"
            && matches!(&self.target, VerifiedOwnerTarget::Runtime)
        {
            // The old release metadata route does not require the read capability.
            Ok(())
        } else {
            Err(RuntimeMetadataDenied::Unauthorized)
        }
    }
}

#[cfg(test)]
#[path = "verified_read_admission_tests.rs"]
mod tests;

// Private application response envelope for already observed ordinary GET
// refusals only. No listener/admission or cookie effects.
#[path = "outer_refusal_envelope.rs"]
pub(crate) mod outer_refusal_envelope;

//! Pure response projection of the existing /v1/conversations analysis_policy.
//! Inputs are already verified, same-owner stored row and policy snapshot
//! facts from the missing trusted effect adapter. This is not authorization,
//! policy mutation, AI permission, event eligibility, or a store operation.
//! The existing read-admission gate remains mandatory before list access.
use crate::{conversations::ConversationListRow, AdmittedOwner};
use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReadCapabilityFact {
    Enabled,
    Disabled,
    Unverified,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ConversationKind {
    Direct,
    Group,
    Channel,
    Unknown,
    TelegramBot,
}
impl ConversationKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Group => "group",
            Self::Channel => "channel",
            Self::Unknown => "unknown",
            Self::TelegramBot => "telegram_bot",
        }
    }
    fn default_enabled(self) -> bool {
        self == Self::Direct
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PolicyAction {
    Allow,
    Ignore,
    Inherit,
}
impl PolicyAction {
    fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Ignore => "ignore",
            Self::Inherit => "inherit",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WorkspacePolicyScope<'a> {
    pub(crate) owner: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) source: &'a str,
    pub(crate) account_ref: &'a str,
    pub(crate) peer_id: &'a str,
    pub(crate) chat_name: &'a str,
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct ExplicitRule<'a> {
    pub(crate) action: PolicyAction,
    pub(crate) reason: Option<&'a str>,
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct LegacyExclusion<'a> {
    pub(crate) reason: Option<&'a str>,
}

/// The trusted adapter must correlate these facts with this exact resolved chat
/// and read a consistent owner-scoped snapshot of the existing policy tables.
/// No field is a caller assertion or a substitute for real admission.
#[derive(Clone, Copy, Debug)]
pub(crate) struct VerifiedWorkspacePolicyFacts<'a> {
    pub(crate) scope: WorkspacePolicyScope<'a>,
    pub(crate) read: ReadCapabilityFact,
    pub(crate) kind: ConversationKind,
    pub(crate) explicit_rule: Option<ExplicitRule<'a>>,
    pub(crate) exclusion: Option<LegacyExclusion<'a>>,
    pub(crate) default_override: Option<bool>,
    /// Exact existing user preference value == "1", independently verified.
    pub(crate) account_pref_is_one: bool,
    pub(crate) revision: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WorkspaceProjectionError {
    ReadCapabilityDisabled,
    ReadCapabilityUnverified,
    ScopeMismatch,
    InvalidFacts,
}

/// Produces only the analysis_policy response object, never a new capability.
/// Default/inherit/explicit/exclusion/account preference semantics match
/// workspace_chat_rules + evaluate_workspace_chat for a consistent snapshot.
/// Unexpected malformed facts are refused instead of coerced into an allow.
pub(crate) fn project_workspace_policy(
    owner: &AdmittedOwner<'_>,
    row: &ConversationListRow,
    facts: VerifiedWorkspacePolicyFacts<'_>,
) -> Result<Value, WorkspaceProjectionError> {
    let scope = WorkspacePolicyScope {
        owner: owner.user_id(),
        conversation_id: &row.id,
        source: &row.source,
        account_ref: &row.account_ref,
        peer_id: &row.peer_id,
        chat_name: &row.sender,
    };
    project_workspace_policy_for_scope(owner, scope, facts)
}

/// Share the same projection with an authoritative direct-chat snapshot.
/// The owner and exact selected scope must still agree with trusted facts.
pub(crate) fn project_workspace_policy_for_scope(
    owner: &AdmittedOwner<'_>,
    scope: WorkspacePolicyScope<'_>,
    facts: VerifiedWorkspacePolicyFacts<'_>,
) -> Result<Value, WorkspaceProjectionError> {
    // Defensive response gate only, never establishes an admitted owner.
    match facts.read {
        ReadCapabilityFact::Enabled => (),
        ReadCapabilityFact::Disabled => {
            return Err(WorkspaceProjectionError::ReadCapabilityDisabled)
        }
        ReadCapabilityFact::Unverified => {
            return Err(WorkspaceProjectionError::ReadCapabilityUnverified)
        }
    }
    if scope.owner != owner.user_id() || scope != facts.scope {
        return Err(WorkspaceProjectionError::ScopeMismatch);
    }
    if scope.conversation_id.is_empty()
        || scope.conversation_id.chars().count() > 128
        || scope
            .conversation_id
            .trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
            != scope.conversation_id
        || scope.source.is_empty()
        || facts.revision < 0
    {
        return Err(WorkspaceProjectionError::InvalidFacts);
    }
    // Existing SQL CASE and COALESCE: a legacy exclusion forces ignore even
    // when an explicit rule says allow. Preserve rule reason precedence,
    // including the empty string rather than falling through to exclusion.
    let action = if facts.exclusion.is_some() {
        PolicyAction::Ignore
    } else {
        facts
            .explicit_rule
            .map(|rule| rule.action)
            .unwrap_or(PolicyAction::Inherit)
    };
    let reason = facts
        .explicit_rule
        .and_then(|rule| rule.reason)
        .or_else(|| facts.exclusion.and_then(|exclusion| exclusion.reason))
        .unwrap_or("");
    let default = facts
        .default_override
        .unwrap_or_else(|| facts.kind.default_enabled());
    let account_disabled = !scope.account_ref.is_empty() && facts.account_pref_is_one;
    let allowed = (action == PolicyAction::Allow || (action == PolicyAction::Inherit && default))
        && facts.exclusion.is_none()
        && !account_disabled;
    Ok(json!({
        "conversation_id": scope.conversation_id,
        "source": scope.source,
        "account_ref": scope.account_ref,
        "peer_id": scope.peer_id,
        "chat_name": scope.chat_name,
        "conversation_kind": facts.kind.as_str(),
        "action": action.as_str(),
        "reason": reason,
        "allowed": allowed,
        "account_ai_disabled": account_disabled,
        "effective_action": if allowed {"allow"} else {"ignore"},
        "policy_revision": facts.revision,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(account: &str) -> ConversationListRow {
        ConversationListRow {
            id: "fixture-chat".into(),
            source: "telegram".into(),
            sender: "Fixture chat".into(),
            identity_id: None,
            updated_at: 12.0,
            account_ref: account.into(),
            peer_id: "fixture-peer".into(),
            preview: None,
            last_at: None,
            unread_count: 0,
            unread_source: "local_mirror".into(),
            unread_observed_at: None,
            display_name: None,
            account_last_at: None,
        }
    }
    fn scope<'a>(
        owner: &'a AdmittedOwner<'a>,
        row: &'a ConversationListRow,
    ) -> WorkspacePolicyScope<'a> {
        WorkspacePolicyScope {
            owner: owner.user_id(),
            conversation_id: &row.id,
            source: &row.source,
            account_ref: &row.account_ref,
            peer_id: &row.peer_id,
            chat_name: &row.sender,
        }
    }
    fn kind(value: &Value) -> ConversationKind {
        match value.as_str().unwrap() {
            "direct" => ConversationKind::Direct,
            "group" => ConversationKind::Group,
            "channel" => ConversationKind::Channel,
            "unknown" => ConversationKind::Unknown,
            "telegram_bot" => ConversationKind::TelegramBot,
            _ => panic!("fixture kind"),
        }
    }
    fn action(value: &Value) -> PolicyAction {
        match value.as_str().unwrap() {
            "allow" => PolicyAction::Allow,
            "ignore" => PolicyAction::Ignore,
            "inherit" => PolicyAction::Inherit,
            _ => panic!("fixture action"),
        }
    }
    #[test]
    fn exact_synthetic_legacy_workspace_policy_projection() {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/workspace_chat_policy.json"))
                .unwrap();
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        let cases = cases.as_array().unwrap();
        assert_eq!(cases.len(), 21);
        for case in cases {
            let item = row(case["account_ref"].as_str().unwrap());
            let read = if case["read_pref"].as_str().is_some_and(|p| {
                matches!(
                    p.trim().to_ascii_lowercase().as_str(),
                    "0" | "false" | "no" | "off"
                )
            }) {
                ReadCapabilityFact::Disabled
            } else {
                ReadCapabilityFact::Enabled
            };
            let facts = VerifiedWorkspacePolicyFacts {
                scope: scope(&owner, &item),
                read,
                kind: kind(&case["kind"]),
                explicit_rule: (!case["rule"].is_null()).then(|| ExplicitRule {
                    action: action(&case["rule"]["action"]),
                    reason: case["rule"]["reason"].as_str(),
                }),
                exclusion: (!case["excluded"].is_null()).then(|| LegacyExclusion {
                    reason: case["excluded"]["reason"].as_str(),
                }),
                default_override: case["override"].as_bool(),
                account_pref_is_one: case["account_pref"].as_str() == Some("1"),
                revision: case["revision"].as_i64().unwrap(),
            };
            let result = project_workspace_policy(&owner, &item, facts);
            let actual = match result {
                Ok(body) => json!({"status":200,"body":body}),
                Err(WorkspaceProjectionError::ReadCapabilityDisabled) => {
                    json!({"status":403,"body":{"error":"read_capability_disabled"}})
                }
                Err(error) => panic!("unexpected fixture error {error:?}"),
            };
            assert_eq!(actual, case["expected"], "{}", case["id"]);
        }
    }
    #[test]
    fn mismatched_or_unverified_scope_refuses_before_projection() {
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        let item = row("fixture-account");
        let facts = VerifiedWorkspacePolicyFacts {
            scope: scope(&owner, &item),
            read: ReadCapabilityFact::Enabled,
            kind: ConversationKind::Direct,
            explicit_rule: None,
            exclusion: None,
            default_override: None,
            account_pref_is_one: false,
            revision: 7,
        };
        for foreign in [
            WorkspacePolicyScope {
                owner: "foreign-owner",
                ..facts.scope
            },
            WorkspacePolicyScope {
                conversation_id: "foreign-chat",
                ..facts.scope
            },
            WorkspacePolicyScope {
                account_ref: "foreign-account",
                ..facts.scope
            },
            WorkspacePolicyScope {
                source: "sms",
                ..facts.scope
            },
            WorkspacePolicyScope {
                peer_id: "foreign-peer",
                ..facts.scope
            },
            WorkspacePolicyScope {
                chat_name: "Foreign name",
                ..facts.scope
            },
        ] {
            assert_eq!(
                project_workspace_policy(
                    &owner,
                    &item,
                    VerifiedWorkspacePolicyFacts {
                        scope: foreign,
                        ..facts
                    }
                ),
                Err(WorkspaceProjectionError::ScopeMismatch)
            );
        }
        assert_eq!(
            project_workspace_policy(
                &owner,
                &item,
                VerifiedWorkspacePolicyFacts {
                    read: ReadCapabilityFact::Unverified,
                    ..facts
                }
            ),
            Err(WorkspaceProjectionError::ReadCapabilityUnverified)
        );
        assert_eq!(
            project_workspace_policy(
                &owner,
                &item,
                VerifiedWorkspacePolicyFacts {
                    read: ReadCapabilityFact::Disabled,
                    revision: -1,
                    ..facts
                }
            ),
            Err(WorkspaceProjectionError::ReadCapabilityDisabled)
        );
        assert_eq!(
            project_workspace_policy(
                &owner,
                &item,
                VerifiedWorkspacePolicyFacts {
                    revision: -1,
                    ..facts
                }
            ),
            Err(WorkspaceProjectionError::InvalidFacts)
        );
    }
}

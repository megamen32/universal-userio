//! Actual primary MCP workspace.policy.evaluate display-only response.
//! Reuse existing verified read gate and canonical owner-scoped query.
//! No new principal, permission, caller registration, worker or write.
use super::{require_verified_read, WorkspacePolicyReadError};
use crate::{
    workspace_chat_policy::{ReadCapabilityFact, WorkspaceProjectionError},
    AdmittedOwner, ReadStore,
};
use serde_json::{json, Value};

fn refusal(message: &str) -> Value {
    json!({"ok":false,"error":message})
}

impl ReadStore {
    /// Exact primary display response once existing owner/read scope and
    /// normalized MCP selection have been admitted. Unsupported argument
    /// shapes or malformed stored facts remain unavailable to outer dispatch.
    pub(crate) fn owner_workspace_policy_evaluate_mcp(
        &self,
        owner: &AdmittedOwner<'_>,
        read: ReadCapabilityFact,
        arguments: &Value,
    ) -> Result<Value, WorkspacePolicyReadError> {
        evaluate_with(read, arguments, |conversation_id| {
            self.workspace_policy_for_conversation_id(owner, conversation_id, read)
        })
    }

    pub(crate) fn owner_workspace_policy_evaluate_mcp_in_snapshot(
        owner: &AdmittedOwner<'_>,
        read: ReadCapabilityFact,
        arguments: &Value,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> Result<Value, WorkspacePolicyReadError> {
        evaluate_with(read, arguments, |conversation_id| {
            Self::workspace_policy_for_conversation_id_in_snapshot(
                owner,
                conversation_id,
                read,
                snapshot,
            )
        })
    }
}

// One argument/response contract, with only the exact existing owner-scoped
// read operation injected by either retained read-snapshot caller.
fn evaluate_with(
    read: ReadCapabilityFact,
    arguments: &Value,
    evaluate: impl FnOnce(&str) -> Result<Value, WorkspacePolicyReadError>,
) -> Result<Value, WorkspacePolicyReadError> {
    if let Err(error) = require_verified_read(read) {
        return match error {
            WorkspacePolicyReadError::Projection(
                WorkspaceProjectionError::ReadCapabilityDisabled,
            ) => Ok(refusal("read_capability_disabled")),
            error => Err(error),
        };
    }
    let args = arguments
        .as_object()
        .ok_or(WorkspacePolicyReadError::InvalidConversationId)?;
    if args.keys().any(|key| key != "conversation_id") {
        return Err(WorkspacePolicyReadError::InvalidConversationId);
    }
    // Primary legacy _required trims Python whitespace before it calls
    // evaluate_workspace_chat, not after owner-scoped alias resolution.
    let Some(conversation_id) = args
        .get("conversation_id")
        .and_then(Value::as_str)
        .map(|s| s.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)))
        .filter(|s| !s.is_empty())
    else {
        return Ok(refusal("field conversation_id: expected a required value"));
    };
    if conversation_id.chars().count() > 128 {
        return Ok(refusal("conversation_id must be at most 128 characters"));
    }
    match evaluate(conversation_id) {
        Ok(chat) => Ok(json!({"ok":true,"chat":chat})),
        Err(WorkspacePolicyReadError::ConversationNotFound) => {
            Ok(refusal("conversation not found"))
        }
        // Corrupt stored alias or policy is not a successful evaluation.
        Err(error) => Err(error),
    }
}
#[cfg(test)]
#[path = "workspace_policy_evaluate_mcp_tests.rs"]
mod tests;

#[path = "workspace_chat_setting_proposal.rs"]
pub(crate) mod proposal;

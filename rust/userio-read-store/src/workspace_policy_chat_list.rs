//! Existing private owner-scoped workspace.policy.chats.list metadata read.
//! No request can manufacture read capability, policy evaluation is display
//! only, no route activation, policy change, event body or new grant.
use super::{
    policy_revision, preference, read_snapshot_with_revision, require_verified_read,
    WorkspacePolicyReadError,
};
use crate::{
    workspace_chat_policy::{ReadCapabilityFact, WorkspacePolicyScope},
    AdmittedOwner, ReadStore,
};
use rusqlite::params;
use serde_json::{json, Value};

pub(crate) struct ChatListFilters<'a> {
    pub(crate) source: &'a str,
    pub(crate) account_ref: &'a str,
    pub(crate) peer_id: &'a str,
    pub(crate) conversation_kind: &'a str,
    pub(crate) action: &'a str,
    pub(crate) query: &'a str,
    pub(crate) limit: i64,
    pub(crate) offset: i64,
}
impl Default for ChatListFilters<'_> {
    fn default() -> Self {
        Self {
            source: "",
            account_ref: "",
            peer_id: "",
            conversation_kind: "",
            action: "",
            query: "",
            limit: 100,
            offset: 0,
        }
    }
}

#[derive(Debug)]
pub(crate) enum ChatListError {
    Read(WorkspacePolicyReadError),
    Storage(rusqlite::Error),
    InvalidLimit,
    InvalidOffset,
    UnsupportedKind,
    UnsupportedAction,
    InvalidProjection,
}
impl From<WorkspacePolicyReadError> for ChatListError {
    fn from(error: WorkspacePolicyReadError) -> Self {
        Self::Read(error)
    }
}
impl From<rusqlite::Error> for ChatListError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

struct SelectedChat {
    id: String,
    source: String,
    account: String,
    peer: String,
    name: String,
    kind: String,
    action: String,
    reason: String,
}

impl ReadStore {
    /// Caller supplies its existing admitted owner and verified read fact.
    /// All selection, status projection and root revision share the same
    /// read-store transaction. No conversation-ID filter is exposed by this
    /// MCP operation; aliases are excluded, never followed into another row.
    pub(crate) fn workspace_policy_chats_list(
        &self,
        owner: &AdmittedOwner<'_>,
        read: ReadCapabilityFact,
        filters: ChatListFilters<'_>,
    ) -> Result<Value, ChatListError> {
        require_verified_read(read)?;
        let snapshot = self.connection.unchecked_transaction()?;
        let body = Self::workspace_policy_chats_list_in_snapshot(owner, read, filters, &snapshot)?;
        snapshot.commit()?;
        Ok(body)
    }

    /// The caller retains the actual same-store read admission and snapshot.
    pub(crate) fn workspace_policy_chats_list_in_snapshot(
        owner: &AdmittedOwner<'_>,
        read: ReadCapabilityFact,
        filters: ChatListFilters<'_>,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> Result<Value, ChatListError> {
        require_verified_read(read)?;
        if !(1..=200).contains(&filters.limit) {
            return Err(ChatListError::InvalidLimit);
        }
        if !(0..=100_000).contains(&filters.offset) {
            return Err(ChatListError::InvalidOffset);
        }
        if !matches!(
            filters.conversation_kind,
            "" | "direct" | "group" | "channel" | "unknown" | "telegram_bot"
        ) {
            return Err(ChatListError::UnsupportedKind);
        }
        if !matches!(filters.action, "" | "allow" | "ignore" | "inherit") {
            return Err(ChatListError::UnsupportedAction);
        }
        // Exact legacy Unicode-codepoint truncation and SQLite LIKE wildcard
        // behavior. Values are bound, never interpolated into SQL.
        let pattern = (!filters.query.is_empty())
            .then(|| format!("%{}%", filters.query.chars().take(128).collect::<String>()));
        let selected: Vec<SelectedChat> = {
            let mut statement = snapshot.prepare(include_str!("workspace_policy_chat_list.sql"))?;
            let rows = statement.query_map(
                params![
                    owner.user_id(),
                    filters.source,
                    filters.account_ref,
                    filters.peer_id,
                    filters.conversation_kind,
                    pattern.as_deref(),
                    filters.action,
                    filters.limit,
                    filters.offset
                ],
                |r| {
                    Ok(SelectedChat {
                        id: r.get(0)?,
                        source: r.get(1)?,
                        account: r.get(2)?,
                        peer: r.get(3)?,
                        name: r.get(4)?,
                        kind: r.get(5)?,
                        action: r.get(6)?,
                        reason: r.get(7)?,
                    })
                },
            )?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let revision = policy_revision(
            preference(snapshot, owner.user_id(), "workspace_policy_revision")?.as_deref(),
        )?;
        let mut chats = Vec::with_capacity(selected.len());
        for selected in selected {
            let scope = WorkspacePolicyScope {
                owner: owner.user_id(),
                conversation_id: &selected.id,
                source: &selected.source,
                account_ref: &selected.account,
                peer_id: &selected.peer,
                chat_name: &selected.name,
            };
            let mut projected = read_snapshot_with_revision(
                snapshot,
                owner,
                &selected.id,
                Some(scope),
                read,
                Some(revision),
            )?;
            let map = projected
                .as_object_mut()
                .ok_or(ChatListError::InvalidProjection)?;
            if map.remove("policy_revision").and_then(|v| v.as_i64()) != Some(revision)
                || map.get("conversation_kind").and_then(Value::as_str)
                    != Some(selected.kind.as_str())
                || map.get("action").and_then(Value::as_str) != Some(selected.action.as_str())
                || map.get("reason").and_then(Value::as_str) != Some(selected.reason.as_str())
            {
                return Err(ChatListError::InvalidProjection);
            }
            chats.push(projected);
        }
        Ok(json!({"ok":true,"chats":chats,"revision":revision}))
    }
}

#[cfg(test)]
#[path = "workspace_policy_chat_list_tests.rs"]
mod tests;

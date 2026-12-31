//! Exact legacy pre-token bounded context metadata window. This is not the
//! final context: no body, attachments, token allocation or model invocation.
use crate::{
    owner_messages_after_metadata::{
        resolve_owner_alias_snapshot, resolve_store_anchor_snapshot, OwnerMessagesAfterError,
    },
    AdmittedOwner, ReadStore,
};
use rusqlite::{params, Connection, Row};

const CONVERSATION_EXISTS: &str = "SELECT 1 FROM main.conversations WHERE user_id=?1 AND id=?2";
const WINDOW_BASE:&str="SELECT rowid,source,message_id,direction,received_at FROM main.messages WHERE user_id=?1 AND conversation_id=?2";
const BEFORE_ANCHOR:&str=" AND (received_at,rowid)<(SELECT received_at,rowid FROM main.messages WHERE user_id=?1 AND rowid=?3)";
const WINDOW_TAIL: &str = " AND deleted_at IS NULL ORDER BY received_at DESC,rowid DESC LIMIT ?";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ObservedContextLimits<'a> {
    pub(crate) owner: &'a str,
    pub(crate) message_count: i64,
    pub(crate) max_message_count: i64,
    pub(crate) token_budget: i64,
    pub(crate) max_token_budget: i64,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct BoundedContextSelection<'a> {
    pub(crate) conversation_id: &'a str,
    pub(crate) current_message_id: &'a str,
    pub(crate) current_message_source: &'a str,
    pub(crate) current_message_rowid: Option<i64>,
    pub(crate) before_message_id: &'a str,
    pub(crate) message_limit: Option<i64>,
    pub(crate) token_limit: Option<i64>,
}

#[derive(Debug, PartialEq)]
pub(crate) struct ContextMetadataRow {
    pub(crate) rowid: i64,
    pub(crate) source: String,
    pub(crate) message_id: String,
    pub(crate) direction: String,
    pub(crate) received_at: f64,
}

#[derive(Debug)]
pub(crate) enum ContextWindowError {
    MissingLimits,
    IncoherentLimits,
    InvalidMessageLimit,
    InvalidTokenLimit,
    MissingConversation,
    AnchorOrAlias(OwnerMessagesAfterError),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for ContextWindowError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}
impl From<OwnerMessagesAfterError> for ContextWindowError {
    fn from(error: OwnerMessagesAfterError) -> Self {
        Self::AnchorOrAlias(error)
    }
}
fn context_row(row: &Row<'_>) -> rusqlite::Result<ContextMetadataRow> {
    Ok(ContextMetadataRow {
        rowid: row.get(0)?,
        source: row.get(1)?,
        message_id: row.get(2)?,
        direction: row.get(3)?,
        received_at: row.get(4)?,
    })
}
pub(super) fn read_snapshot(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    selection: BoundedContextSelection<'_>,
    limits: Option<ObservedContextLimits<'_>>,
) -> Result<Vec<ContextMetadataRow>, ContextWindowError> {
    use ContextWindowError::*;
    let conversation = resolve_owner_alias_snapshot(db, owner, selection.conversation_id)?;
    let limits = limits.ok_or(MissingLimits)?;
    if limits.owner != owner.user_id()
        || !(0..=1000).contains(&limits.max_message_count)
        || !(0..=limits.max_message_count).contains(&limits.message_count)
        || !(0..=100_000).contains(&limits.max_token_budget)
        || !(0..=limits.max_token_budget).contains(&limits.token_budget)
    {
        return Err(IncoherentLimits);
    }
    let count = selection.message_limit.unwrap_or(limits.message_count);
    let tokens = selection.token_limit.unwrap_or(limits.token_budget);
    if !(0..=limits.max_message_count).contains(&count) {
        return Err(InvalidMessageLimit);
    }
    if !(0..=limits.max_token_budget).contains(&tokens) {
        return Err(InvalidTokenLimit);
    }
    // Legacy validates budgets then returns empty before conversation check.
    if count == 0 || tokens == 0 {
        return Ok(Vec::new());
    }
    if !db
        .prepare(CONVERSATION_EXISTS)?
        .exists(params![owner.user_id(), conversation])?
    {
        return Err(MissingConversation);
    }
    let current = if selection.before_message_id.is_empty() {
        selection.current_message_id
    } else {
        selection.before_message_id
    };
    let anchor_requested = !current.is_empty() || selection.current_message_rowid.is_some();
    let anchor = if anchor_requested {
        let Some(rowid) = resolve_store_anchor_snapshot(
            db,
            owner,
            &conversation,
            current,
            selection.current_message_source,
            selection.current_message_rowid,
        )?
        else {
            return Ok(Vec::new());
        };
        Some(rowid)
    } else {
        None
    };
    let mut result = if let Some(rowid) = anchor {
        let sql = format!("{WINDOW_BASE}{BEFORE_ANCHOR}{WINDOW_TAIL}");
        let mut statement = db.prepare(&sql)?;
        let rows = statement.query_map(
            params![owner.user_id(), conversation, rowid, count],
            context_row,
        )?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    } else {
        let sql = format!("{WINDOW_BASE}{WINDOW_TAIL}");
        let mut statement = db.prepare(&sql)?;
        let rows =
            statement.query_map(params![owner.user_id(), conversation, count], context_row)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    result.reverse();
    Ok(result)
}

impl ReadStore {
    /// Retained exact owner context-limit observations are mandatory. The
    /// native caller and content/token stages remain missing. This only
    /// returns the pre-token, pre-content-filter metadata rows.
    pub(crate) fn bounded_context_metadata_window(
        &self,
        owner: &AdmittedOwner<'_>,
        selection: BoundedContextSelection<'_>,
        limits: Option<ObservedContextLimits<'_>>,
    ) -> Result<Vec<ContextMetadataRow>, ContextWindowError> {
        let snapshot = self.connection.unchecked_transaction()?;
        let result = read_snapshot(&snapshot, owner, selection, limits);
        snapshot.rollback()?;
        result
    }
}

#[cfg(test)]
#[path = "bounded_context_metadata_window_tests.rs"]
mod tests;

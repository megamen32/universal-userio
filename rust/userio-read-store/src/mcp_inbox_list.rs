//! Private primary MCP unread inbox, distinct from chat/history/search.
//! No mark-seen/ACK, provider call, attachment read, or authority creation.
//! Exact proven reply associations only; unproven scopes remain pending.
use crate::{workspace_chat_policy::ReadCapabilityFact, AdmittedOwner, ReadStore};
use rusqlite::{params, params_from_iter, types::Value as SqlValue};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

const TOOL: &str = "userio.inbox.list_new";

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum InboxError {
    Unavailable,
    Unsupported,
    Refused(&'static str),
    Invalid(&'static str),
}

#[derive(Debug, PartialEq, Eq)]
struct InboxSelection {
    source: Option<String>,
    limit: i64,
    ignored: BTreeSet<String>,
}

// No production constructor; existing authority must bind the exact
// authenticated direct-owner MCP request, read decision and selection.
struct VerifiedPrimaryInbox<'s, 'a, 'r> {
    store: &'s ReadStore,
    owner: &'a AdmittedOwner<'a>,
    arguments: &'r Value,
    read: ReadCapabilityFact,
    selection: &'r InboxSelection,
}

#[derive(Debug, PartialEq, Eq)]
enum AssociationUnavailable {
    AliasOrInvalidIdentity,
    AmbiguousOrNoncanonical,
    ExactReplyNeedsResolver,
    ScopeEvidenceUnavailable,
}

#[derive(Debug, PartialEq, Eq)]
struct PendingAssociation {
    rowid: i64,
    conversation_id: String,
    message_id: String,
    reason: AssociationUnavailable,
}

#[derive(Debug, PartialEq)]
enum PrivateInboxPage {
    Complete(Value),
    PendingAssociation(Vec<PendingAssociation>),
}

struct InboxRow {
    rowid: i64,
    source: String,
    message_id: String,
    sender: String,
    body: String,
    received_at: f64,
    conversation_id: String,
    identity_id: Option<String>,
    conversation_source: String,
    has_alias: bool,
    account_ref: String,
}

fn strip(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
}

fn prepare_inbox(arguments: &Value) -> Result<InboxSelection, InboxError> {
    use InboxError::{Invalid, Unsupported};
    let args = arguments.as_object().ok_or(Invalid("invalid arguments"))?;
    if args
        .keys()
        .any(|key| !["channel", "limit", "ignored_chats"].contains(&key.as_str()))
    {
        return Err(Unsupported);
    }
    let mut ignored = BTreeSet::new();
    if let Some(value) = args.get("ignored_chats") {
        let values = value.as_array().filter(|v| v.len() <= 100).ok_or(Invalid(
            "ignored_chats must be an array of at most 100 chat ids",
        ))?;
        for entry in values {
            let item = entry
                .as_str()
                .map(strip)
                .filter(|s| !s.is_empty())
                .ok_or(Invalid("ignored_chats must contain non-empty chat ids"))?;
            ignored.insert(item.to_owned());
        }
    }
    let source = match args.get("channel") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let s = strip(value.as_str().ok_or(Invalid("channel must be a string"))?);
            if s.is_empty() {
                None
            } else {
                if !matches!(
                    s,
                    "mail"
                        | "telegram"
                        | "whatsapp"
                        | "matrix"
                        | "vk"
                        | "sms"
                        | "chatgpt"
                        | "max"
                        | "yandex"
                        | "dion"
                ) {
                    return Err(Unsupported);
                }
                Some(s.to_owned())
            }
        }
    };
    // Unlike channels.list, legacy new_messages passes LIMIT unchanged.
    // 0 is an empty page; negative SQLite LIMIT is unbounded, and >100 is
    // outside this private bounded slice. Never silently clamp.
    let limit = match args.get("limit") {
        None => 50,
        Some(v) => v.as_i64().ok_or(Unsupported)?,
    };
    if !(0..=100).contains(&limit) {
        return Err(Unsupported);
    }
    Ok(InboxSelection {
        source,
        limit,
        ignored,
    })
}

fn unread_rows(
    db: &rusqlite::Connection,
    owner: &AdmittedOwner<'_>,
    selection: &InboxSelection,
) -> Result<Vec<InboxRow>, InboxError> {
    let mut values = vec![SqlValue::Text(owner.user_id().to_owned())];
    let filter=match selection.source.as_deref() {
        None=>"",
        Some("mail" | "email" | "gmail")=>" AND (c.source IN ('mail','email','gmail') OR c.source LIKE 'gmail:%' OR c.source LIKE 'email:%')",
        Some("matrix")=>" AND (c.source='matrix' OR c.source LIKE 'matrix:%')",
        Some(s)=>{values.push(SqlValue::Text(s.to_owned()));" AND c.source=?"},
    };
    values.push(SqlValue::Integer(selection.limit));
    // Exact legacy page retains alias rows, direction/read precedence and
    // unspecified equal-timestamp ties. Extra columns are private witnesses.
    let sql=format!("SELECT m.rowid,m.source,m.message_id,m.sender,m.body,m.received_at,
        c.id,c.identity_id,c.source,EXISTS(SELECT 1 FROM phone_conversation_aliases a WHERE a.user_id=c.user_id AND a.old_id=c.id),c.account_ref
        FROM messages m JOIN conversations c ON c.user_id=m.user_id AND c.id=m.conversation_id
        WHERE m.user_id=? AND m.direction='incoming' AND m.deleted_at IS NULL
          AND COALESCE(m.provider_read,m.seen_at IS NOT NULL)=0 {filter}
        ORDER BY m.received_at DESC LIMIT ?");
    let mut stmt = db.prepare(&sql).map_err(|_| InboxError::Unavailable)?;
    let rows = stmt
        .query_map(params_from_iter(values), |r| {
            Ok(InboxRow {
                rowid: r.get(0)?,
                source: r.get(1)?,
                message_id: r.get(2)?,
                sender: r.get(3)?,
                body: r.get(4)?,
                received_at: r.get(5)?,
                conversation_id: r.get(6)?,
                identity_id: r.get(7)?,
                conversation_source: r.get(8)?,
                has_alias: r.get(9)?,
                account_ref: r.get(10)?,
            })
        })
        .map_err(|_| InboxError::Unavailable)?;
    rows.collect::<rusqlite::Result<_>>()
        .map_err(|_| InboxError::Unavailable)
}

struct CurrentRow {
    rowid: i64,
    conversation_id: String,
    direction: String,
    provider_reply_to: Option<String>,
}

/// Same legacy message lookup semantics, in one bounded batch for visible
/// selected rows. Only the exact unique live locator can prove no reply
/// target. The resolver can use other metadata, but never when target empty.
fn current_rows(
    db: &rusqlite::Connection,
    owner: &AdmittedOwner<'_>,
    rows: &[InboxRow],
) -> Result<BTreeMap<i64, Vec<CurrentRow>>, InboxError> {
    let locators: Vec<_> = rows
        .iter()
        .filter(|r| {
            !r.has_alias
                && !r.message_id.is_empty()
                && !r.conversation_id.is_empty()
                && !r.conversation_source.is_empty()
                && r.conversation_source.is_ascii()
        })
        .map(|r| {
            json!([
                r.rowid,
                r.message_id,
                r.conversation_source.to_ascii_lowercase()
            ])
        })
        .collect();
    if locators.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut stmt=db.prepare("WITH requested(slot,message_id,source) AS (
          SELECT json_extract(value,'$[0]'),json_extract(value,'$[1]'),json_extract(value,'$[2]') FROM json_each(?2)
        ) SELECT q.slot, (SELECT json_group_array(json_array(rowid,conversation_id,direction,provider_reply_to))
          FROM (SELECT m.rowid AS rowid,m.conversation_id,m.direction,m.provider_reply_to
            FROM messages m WHERE m.user_id=?1 AND m.message_id=q.message_id
             AND m.deleted_at IS NULL AND (CASE WHEN q.source IN ('mail','email','gmail')
               THEN m.source IN ('mail','email','gmail') OR m.source LIKE 'gmail:%' OR m.source LIKE 'email:%'
               ELSE m.source=q.source END)
            ORDER BY m.received_at DESC LIMIT 2)) FROM requested q")
        .map_err(|_|InboxError::Unavailable)?;
    let mapped = stmt
        .query_map(params![owner.user_id(), json!(locators).to_string()], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|_| InboxError::Unavailable)?;
    let mut out: BTreeMap<i64, Vec<CurrentRow>> = BTreeMap::new();
    for row in mapped {
        let (slot, encoded) = row.map_err(|_| InboxError::Unavailable)?;
        let decoded: Vec<(i64, String, String, Option<String>)> =
            serde_json::from_str(&encoded).map_err(|_| InboxError::Unavailable)?;
        if decoded.len() > 2 {
            return Err(InboxError::Unavailable);
        }
        let current = decoded
            .into_iter()
            .map(
                |(rowid, conversation_id, direction, provider_reply_to)| CurrentRow {
                    rowid,
                    conversation_id,
                    direction,
                    provider_reply_to,
                },
            )
            .collect();
        if out.insert(slot, current).is_some() {
            return Err(InboxError::Unavailable);
        }
    }
    Ok(out)
}

impl ReadStore {
    fn project_private_mcp_inbox(
        &self,
        tool: &str,
        arguments: &Value,
        verified: Option<&VerifiedPrimaryInbox<'_, '_, '_>>,
    ) -> Result<PrivateInboxPage, InboxError> {
        use InboxError::{Refused, Unavailable, Unsupported};
        let verified = verified.ok_or(Unavailable)?;
        if tool != TOOL {
            return Err(Unsupported);
        }
        if !std::ptr::eq(self, verified.store) || !std::ptr::eq(arguments, verified.arguments) {
            return Err(Unavailable);
        }
        match verified.read {
            ReadCapabilityFact::Enabled => {}
            ReadCapabilityFact::Disabled => return Err(Refused("read_capability_disabled")),
            ReadCapabilityFact::Unverified => return Err(Unavailable),
        }
        let selection = prepare_inbox(arguments)?;
        if &selection != verified.selection {
            return Err(Unavailable);
        }
        // Match the primary stored-list boundary: production requires a
        // genuinely read-only SQLite handle. Only an owned cfg(test) fixture
        // may use a writable in-memory handle explicitly frozen query-only.
        let readonly = self
            .connection
            .is_readonly("main")
            .map_err(|_| Unavailable)?;
        #[cfg(test)]
        let readonly = readonly
            || self
                .connection
                .query_row("PRAGMA query_only", [], |row| row.get::<_, i64>(0))
                .map_err(|_| Unavailable)?
                == 1;
        if !readonly {
            return Err(Unavailable);
        }
        let snapshot = self
            .connection
            .unchecked_transaction()
            .map_err(|_| Unavailable)?;
        let page = Self::project_inbox_page(
            &snapshot,
            verified.owner,
            &selection,
            nonmax_association::resolve,
        )?;
        snapshot.commit().map_err(|_| Unavailable)?;
        Ok(page)
    }

    /// The actual retained primary owner-read gate already checked both
    /// token receipts at this point. Canonical no-reply pages,
    /// exact non-MAX scope and verified MAX positive receipt links share
    /// this retained snapshot. Unavailable scope/receipt evidence refuses the page,
    /// not an inferred absence or a partial response.
    pub(crate) fn owner_primary_mcp_inbox_in_snapshot(
        &self,
        owner: &AdmittedOwner<'_>,
        read: ReadCapabilityFact,
        arguments: &Value,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> Result<Value, InboxError> {
        use InboxError::{Refused, Unavailable};
        match read {
            ReadCapabilityFact::Enabled => (),
            ReadCapabilityFact::Disabled => return Err(Refused("read_capability_disabled")),
            ReadCapabilityFact::Unverified => return Err(Unavailable),
        }
        let selection = prepare_inbox(arguments)?;
        self.verify_inbox_snapshot(snapshot)?;
        match Self::project_inbox_page(
            snapshot,
            owner,
            &selection,
            nonmax_association::resolve_verified_reply,
        )? {
            PrivateInboxPage::Complete(body) => Ok(body),
            PrivateInboxPage::PendingAssociation(_) => Err(Unavailable),
        }
    }

    /// The stored single-message route shares this exact canonical reply
    /// resolver. The caller has already selected a unique visible row in this
    /// same admitted snapshot; require the full row identity again before
    /// invoking the existing scope/receipt checks.
    pub(crate) fn owner_primary_message_reply_in_snapshot(
        &self,
        owner: &AdmittedOwner<'_>,
        rowid: i64,
        source: &str,
        message_id: &str,
        conversation_id: &str,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> Result<Value, InboxError> {
        use InboxError::Unavailable;
        self.verify_inbox_snapshot(snapshot)?;
        let row = snapshot.query_row(
            "SELECT m.rowid,m.source,m.message_id,m.sender,m.body,m.received_at,
             c.id,c.identity_id,c.source,EXISTS(SELECT 1 FROM main.phone_conversation_aliases a
             WHERE a.user_id=c.user_id AND a.old_id=c.id),c.account_ref
             FROM main.messages m JOIN main.conversations c ON c.user_id=m.user_id AND c.id=m.conversation_id
             WHERE m.user_id=?1 COLLATE BINARY AND m.rowid=?2 AND m.source=?3 COLLATE BINARY
             AND m.message_id=?4 COLLATE BINARY AND c.id=?5 COLLATE BINARY
             AND m.direction='incoming' AND m.deleted_at IS NULL",
            params![owner.user_id(),rowid,source,message_id,conversation_id],
            |r| Ok(InboxRow {
                rowid:r.get(0)?,source:r.get(1)?,message_id:r.get(2)?,sender:r.get(3)?,
                body:r.get(4)?,received_at:r.get(5)?,conversation_id:r.get(6)?,
                identity_id:r.get(7)?,conversation_source:r.get(8)?,has_alias:r.get(9)?,account_ref:r.get(10)?,
            }),
        ).map_err(|_|Unavailable)?;
        let mut current = current_rows(snapshot, owner, std::slice::from_ref(&row))?;
        let matches = current.remove(&rowid).ok_or(Unavailable)?;
        if !current.is_empty() || matches.len() != 1 {
            return Err(Unavailable);
        }
        nonmax_association::resolve_verified_reply(snapshot, owner, &row, &matches[0])
            .map_err(|_| Unavailable)
    }

    /// Reuse exact canonical association lookup for a selected ordinary
    /// incoming conversation message. No reply is distinct from unavailable
    /// scope proof; ambiguous canonical matches are explicit legacy denial.
    pub(crate) fn primary_conversation_message_association_in_snapshot(
        &self,
        owner: &AdmittedOwner<'_>,
        source: &str,
        message_id: &str,
        conversation_id: &str,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> Result<Option<Value>, InboxError> {
        use InboxError::Unavailable;
        if !std::ptr::eq(&self.connection, &**snapshot)
            || snapshot.is_autocommit()
            || !self
                .connection
                .is_readonly("main")
                .map_err(|_| Unavailable)?
        {
            return Err(Unavailable);
        }
        let mut statement=snapshot.prepare("SELECT m.rowid,m.source,m.message_id,m.sender,m.body,m.received_at,
             c.id,c.identity_id,c.source,EXISTS(SELECT 1 FROM main.phone_conversation_aliases a
             WHERE a.user_id=c.user_id AND a.old_id=c.id),c.account_ref
             FROM main.messages m JOIN main.conversations c ON c.user_id=m.user_id AND c.id=m.conversation_id
             WHERE m.user_id=?1 COLLATE BINARY AND m.source=?2 COLLATE BINARY AND m.message_id=?3 COLLATE BINARY
             AND c.id=?4 COLLATE BINARY AND m.direction='incoming' AND m.deleted_at IS NULL LIMIT 2").map_err(|_|Unavailable)?;
        let rows = statement
            .query_map(
                params![owner.user_id(), source, message_id, conversation_id],
                |r| {
                    Ok(InboxRow {
                        rowid: r.get(0)?,
                        source: r.get(1)?,
                        message_id: r.get(2)?,
                        sender: r.get(3)?,
                        body: r.get(4)?,
                        received_at: r.get(5)?,
                        conversation_id: r.get(6)?,
                        identity_id: r.get(7)?,
                        conversation_source: r.get(8)?,
                        has_alias: r.get(9)?,
                        account_ref: r.get(10)?,
                    })
                },
            )
            .map_err(|_| Unavailable)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|_| Unavailable)?;
        let [row] = rows.as_slice() else {
            return Err(Unavailable);
        };
        let mut current = current_rows(snapshot, owner, &rows)?;
        let Some(matches) = current.remove(&row.rowid) else {
            return Err(Unavailable);
        };
        if !current.is_empty() {
            return Err(Unavailable);
        }
        if matches.len() > 1 {
            return Ok(Some(
                json!({"status":"denied","reason":"canonical_message_ambiguous"}),
            ));
        }
        let Some(found) = matches.first() else {
            return Ok(None);
        };
        if found.conversation_id != row.conversation_id
            || found.direction != "incoming"
            || found
                .provider_reply_to
                .as_deref()
                .is_none_or(|s| strip(s).is_empty())
        {
            return Ok(None);
        }
        if found.rowid != row.rowid {
            return Err(Unavailable);
        }
        self.owner_primary_message_reply_in_snapshot(
            owner,
            row.rowid,
            source,
            message_id,
            conversation_id,
            snapshot,
        )
        .map(Some)
    }

    fn verify_inbox_snapshot(
        &self,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> Result<(), InboxError> {
        use InboxError::Unavailable;
        if !std::ptr::eq(&self.connection, &**snapshot)
            || snapshot.is_autocommit()
            || !self
                .connection
                .is_readonly("main")
                .map_err(|_| Unavailable)?
            || !self
                .connection
                .query_row("PRAGMA query_only", [], |row| row.get::<_, bool>(0))
                .map_err(|_| Unavailable)?
            || !self
                .inspect_core_read_schema()
                .map_err(|_| Unavailable)?
                .issues()
                .is_empty()
        {
            return Err(Unavailable);
        }
        Ok(())
    }

    /// The actual fixed unread resource has a different legacy contract:
    /// one plain 100-row page, no task-reply association or tool wrapper.
    pub(crate) fn owner_primary_mcp_unread_resource_in_snapshot(
        &self,
        owner: &AdmittedOwner<'_>,
        read: ReadCapabilityFact,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> Result<Value, InboxError> {
        self.owner_plain_unread_in_snapshot(owner, read, None, 100, snapshot)
    }

    /// The ordinary legacy GET is one plain 50-row page. It accepts a
    /// case-sensitive raw channel filter, never the MCP tool's normalized
    /// allowlist, requested limit, ignored chats, or reply associations.
    pub(crate) fn owner_configured_http_inbox_in_snapshot(
        &self,
        owner: &AdmittedOwner<'_>,
        read: ReadCapabilityFact,
        source: Option<&str>,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> Result<Value, InboxError> {
        self.owner_plain_unread_in_snapshot(owner, read, source, 50, snapshot)
    }

    fn owner_plain_unread_in_snapshot(
        &self,
        owner: &AdmittedOwner<'_>,
        read: ReadCapabilityFact,
        source: Option<&str>,
        limit: i64,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> Result<Value, InboxError> {
        use InboxError::{Refused, Unavailable};
        match read {
            ReadCapabilityFact::Enabled => (),
            ReadCapabilityFact::Disabled => return Err(Refused("read_capability_disabled")),
            ReadCapabilityFact::Unverified => return Err(Unavailable),
        }
        self.verify_inbox_snapshot(snapshot)?;
        let selection = InboxSelection {
            source: source.map(str::to_owned),
            limit,
            ignored: BTreeSet::new(),
        };
        let messages = unread_rows(snapshot, owner, &selection)?
            .into_iter()
            .map(plain_inbox_row)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(json!({"messages":messages}))
    }

    fn project_inbox_page(
        snapshot: &rusqlite::Transaction<'_>,
        owner: &AdmittedOwner<'_>,
        selection: &InboxSelection,
        resolve_association: impl Fn(
            &rusqlite::Connection,
            &AdmittedOwner<'_>,
            &InboxRow,
            &CurrentRow,
        ) -> Result<Value, AssociationUnavailable>,
    ) -> Result<PrivateInboxPage, InboxError> {
        use InboxError::Unavailable;
        let rows: Vec<_> = unread_rows(snapshot, owner, selection)?
            .into_iter()
            .filter(|r| !selection.ignored.contains(&r.conversation_id))
            .collect();
        let mut current = current_rows(snapshot, owner, &rows)?;
        let mut pending = Vec::new();
        let mut messages = Vec::new();
        for row in rows {
            let matches = current.remove(&row.rowid).unwrap_or_default();
            let mut association = None;
            let reason = if row.has_alias
                || row.message_id.is_empty()
                || row.conversation_id.is_empty()
                || !row.conversation_source.is_ascii()
                || row.conversation_source.is_empty()
            {
                Some(AssociationUnavailable::AliasOrInvalidIdentity)
            } else if matches.len() != 1
                || matches[0].rowid != row.rowid
                || matches[0].conversation_id != row.conversation_id
                || matches[0].direction != "incoming"
            {
                Some(AssociationUnavailable::AmbiguousOrNoncanonical)
            } else if matches[0]
                .provider_reply_to
                .as_deref()
                .is_some_and(|s| !strip(s).is_empty())
            {
                match resolve_association(snapshot, owner, &row, &matches[0]) {
                    Ok(value) => {
                        association = Some(value);
                        None
                    }
                    Err(reason) => Some(reason),
                }
            } else {
                None
            };
            if let Some(reason) = reason {
                pending.push(PendingAssociation {
                    rowid: row.rowid,
                    conversation_id: row.conversation_id,
                    message_id: row.message_id,
                    reason,
                });
                continue;
            }
            let mut message = plain_inbox_row(row)?;
            if let Some(association) = association {
                message
                    .as_object_mut()
                    .ok_or(Unavailable)?
                    .insert("task_reply_association".to_owned(), association);
            }
            messages.push(message);
        }
        if !current.is_empty() {
            return Err(Unavailable);
        }
        if !pending.is_empty() {
            // No public partial success, fabricated association, extra rows,
            // or guessed absence. Keep the unresolved exact locators only.
            return Ok(PrivateInboxPage::PendingAssociation(pending));
        }
        Ok(PrivateInboxPage::Complete(
            json!({"ok":true,"messages":messages}),
        ))
    }
}

fn plain_inbox_row(row: InboxRow) -> Result<Value, InboxError> {
    if !row.received_at.is_finite() {
        return Err(InboxError::Unavailable);
    }
    Ok(
        json!({"source":row.source,"message_id":row.message_id,"sender":row.sender,"body":row.body,
        "received_at":row.received_at,"conversation_id":row.conversation_id,"identity_id":row.identity_id}),
    )
}

#[path = "mcp_inbox_max_association.rs"]
mod max_association;
#[path = "mcp_inbox_nonmax_association.rs"]
mod nonmax_association;

#[cfg(test)]
#[path = "mcp_inbox_list_tests.rs"]
mod tests;

//! Exact primary UserIOMcpSurface plain stored userio.channels.list body.
//! The separate dispatcher has different post-filter semantics and is not
//! accepted here. No GET admission conversion, provider, or ACK. The real
//! primary transport owns stored-personal admission and snapshot.
use crate::{workspace_chat_policy::ReadCapabilityFact, AdmittedOwner, ReadStore};
use serde_json::{json, Value};
use std::collections::BTreeSet;
const TOOL: &str = "userio.channels.list";

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum McpListError {
    Unavailable,
    Unsupported,
    Refused(&'static str),
    Invalid(&'static str),
}

/// Exact independently observed primary plain stored-adapter selection.
/// Empty allowed set is distinct from an absent filter.
#[derive(Debug, PartialEq, Eq)]
struct ListSelection {
    source: Option<String>,
    limit: i64,
    ignored: BTreeSet<String>,
    allowed: Option<BTreeSet<String>>,
}

/// No production constructor. A future primary MCP authority must bind the
/// actual authenticated direct owner, same store, exact schema-normalized
/// argument object, verified read decision and observed adapter selection.
/// It must not issue this fact for scoped/delegated/service authority.
struct VerifiedPrimaryMcpList<'s, 'a, 'r> {
    store: &'s ReadStore,
    owner: &'a AdmittedOwner<'a>,
    arguments: &'r Value,
    read: ReadCapabilityFact,
    selection: &'r ListSelection,
}

fn strip(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
}

fn prepare_plain_list(arguments: &Value) -> Result<ListSelection, McpListError> {
    use McpListError::{Invalid, Unsupported};
    let args = arguments.as_object().ok_or(Invalid("invalid arguments"))?;
    const KNOWN: &[&str] = &[
        "channel",
        "limit",
        "ignored_chats",
        "search",
        "scope",
        "mode",
        "match_type",
        "offset",
        "conversation_ids",
        "account_ref",
    ];
    if args.keys().any(|key| !KNOWN.contains(&key.as_str())) {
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
    // Search branch is a different response and operation. Unknown nonstring
    // values cannot have passed the actual transport schema validation.
    if args
        .get("search")
        .is_some_and(|v| !v.is_null() && v.as_str().map_or(true, |s| !strip(s).is_empty()))
    {
        return Err(Unsupported);
    }
    let source = match args.get("channel") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let channel = strip(value.as_str().ok_or(Invalid("channel must be a string"))?);
            if channel.is_empty() {
                None
            } else {
                if !channel.is_ascii() {
                    return Err(Unsupported);
                }
                Some(match channel.to_ascii_lowercase().as_str() {
                    "mail" | "gmail" | "email" => "mail".to_owned(),
                    "telegram" | "whatsapp" | "matrix" | "vk" | "yandex" | "dion" => {
                        channel.to_ascii_lowercase()
                    }
                    // SMS sync and ChatGPT are provider-backed; MAX has a
                    // separate live second title read. Never silently replace.
                    "sms" | "chatgpt" | "max" => return Err(Unsupported),
                    _ => return Err(Invalid("unknown channel")),
                })
            }
        }
    };
    // Actual transport normalizes integer strings/floats before this gate.
    // Plain StoredChannelAdapter clamps signed values to [1,100].
    let limit = match args.get("limit") {
        None => 100,
        Some(value) => value
            .as_i64()
            .map(|n| n.clamp(1, 100))
            .or_else(|| value.as_u64().map(|n| n.clamp(1, 100) as i64))
            .ok_or(Invalid("invalid limit"))?,
    };
    let allowed = match args.get("conversation_ids") {
        None => None,
        Some(value) => {
            let values = value
                .as_array()
                .ok_or(Invalid("conversation_ids must be an array"))?;
            if values.len() > 100 {
                return Err(Unsupported);
            }
            let mut ids = BTreeSet::new();
            for entry in values {
                let item = strip(
                    entry
                        .as_str()
                        .ok_or(Invalid("conversation_ids must contain strings"))?,
                );
                if !item.is_empty() {
                    ids.insert(item.to_owned());
                }
            }
            Some(ids)
        }
    };
    // Legacy plain list ignores account_ref entirely. Refuse an apparently
    // narrowed request until a trusted exact selection can actually honor it.
    if args
        .get("account_ref")
        .is_some_and(|v| !v.is_null() && v.as_str().map_or(true, |s| !strip(s).is_empty()))
    {
        return Err(Unsupported);
    }
    // offset/scope/mode/match_type are legacy no-search no-ops. There are
    // no pagination metadata fields in the plain list envelope.
    Ok(ListSelection {
        source,
        limit,
        ignored,
        allowed,
    })
}

fn public_channel(source: &str) -> &str {
    if matches!(source, "mail" | "email" | "gmail")
        || source.starts_with("gmail:")
        || source.starts_with("email:")
    {
        "mail"
    } else if source.starts_with("matrix:") {
        "matrix"
    } else {
        source
    }
}

impl ReadStore {
    /// Complete private plain-list body, not an exposed MCP success. All rows
    /// derive from the existing owner-bound selection inside one read snapshot.
    fn project_private_mcp_channels_list(
        &self,
        tool: &str,
        arguments: &Value,
        verified: Option<&VerifiedPrimaryMcpList<'_, '_, '_>>,
    ) -> Result<Value, McpListError> {
        use McpListError::{Refused, Unavailable, Unsupported};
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
        let selection = prepare_plain_list(arguments)?;
        if &selection != verified.selection {
            return Err(Unavailable);
        }
        // Production must use a genuinely read-only SQLite handle. A
        // disposable in-memory fixture may instead explicitly freeze its
        // connection query-only; that exception is absent from runtime builds.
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
        let result = self.project_plain_list_rows(verified.owner, &selection);
        snapshot.rollback().map_err(|_| Unavailable)?;
        result
    }

    /// The actual primary direct personal receiver already holds its same
    /// verified read capability decision, owner and immutable normalized
    /// arguments inside the current same-store snapshot. Select only the
    /// exact legacy UnifiedChannels StoredChannelAdapter list inheritance
    /// proven by the fixed adapter names; live/provider/search and unproved
    /// account filters refuse before any content query. The original owner
    /// query's unqualified joins rely on the reviewed BINARY schema.
    pub(crate) fn owner_primary_mcp_channels_list_in_snapshot(
        &self,
        owner: &AdmittedOwner<'_>,
        read: ReadCapabilityFact,
        arguments: &Value,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> Result<Value, McpListError> {
        use McpListError::{Refused, Unavailable};
        match read {
            ReadCapabilityFact::Enabled => (),
            ReadCapabilityFact::Disabled => return Err(Refused("read_capability_disabled")),
            ReadCapabilityFact::Unverified => return Err(Unavailable),
        }
        let selection = prepare_plain_list(arguments)?;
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
        {
            return Err(Unavailable);
        }
        // Reobserve the exact existing read schema inside the same read
        // snapshot (no content/credential rows). It refuses temp shadows
        // and explicit collations, so no widened owner equality or joins.
        if !self
            .inspect_core_read_schema()
            .map_err(|_| Unavailable)?
            .issues()
            .is_empty()
        {
            return Err(Unavailable);
        }
        self.project_plain_list_rows(owner, &selection)
    }

    fn project_plain_list_rows(
        &self,
        owner: &AdmittedOwner<'_>,
        selection: &ListSelection,
    ) -> Result<Value, McpListError> {
        use McpListError::Unavailable;
        // Channel family and global limit ONLY here; legacy primary surface
        // applies caller conversation IDs and ignored chats after selection.
        let rows = self
            .conversations(
                owner,
                selection.source.as_deref(),
                false,
                selection.limit,
                None,
                None,
            )
            .map_err(|_| Unavailable)?;
        let mut chats = Vec::new();
        for row in rows {
            if selection
                .allowed
                .as_ref()
                .is_some_and(|ids| !ids.contains(&row.id))
                || selection.ignored.contains(&row.id)
            {
                continue;
            }
            let title = row
                .display_name
                .as_deref()
                .filter(|s| !s.is_empty())
                .or_else(|| row.identity_id.as_deref().filter(|s| !s.is_empty()))
                .unwrap_or(&row.sender);
            let fields=userio_core::read_contract::project_stored_chat_fields(&json!({
                "title":title,"preview":row.preview.as_deref().unwrap_or(""),"unread":row.unread_count
            })).ok_or(Unavailable)?;
            let mut body = fields.as_object().ok_or(Unavailable)?.clone();
            body.insert("id".into(), json!(row.id));
            body.insert("channel".into(), json!(public_channel(&row.source)));
            chats.push(Value::Object(body));
        }
        Ok(json!({"ok":true,"chats":chats}))
    }
}

#[cfg(test)]
#[path = "mcp_channels_list_tests.rs"]
mod tests;

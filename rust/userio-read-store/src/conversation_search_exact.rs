//! Actual ordinary chat-list exact search, not message search or guessed
//! fuzzy/semantic completeness. The caller retains verified direct owner.
use crate::{
    search_request_params::{alnum, integer, python_strip},
    workspace_chat_policy::ReadCapabilityFact,
    AdmittedOwner, ReadStore,
};
use rusqlite::{params, Transaction};
use serde_json::{json, Value};
#[path = "conversation_search_fuzzy.rs"]
pub(crate) mod fuzzy;
use std::collections::{BTreeMap, BTreeSet};
use userio_core::{
    search_normalized_terms::prepare_normalized_query, search_raw_normalize::normalize_search_text,
};

pub(crate) struct ConversationSearchOptions<'a> {
    query: &'a str,
    source: Option<String>,
    account: Option<&'a str>,
    limit: i64,
    offset: i64,
    allowed: BTreeSet<&'a str>,
    match_type: &'a str,
}
#[derive(Debug)]
pub(crate) enum ConversationSearchError {
    Invalid(&'static str),
    Unsupported,
    Unavailable,
    Storage(rusqlite::Error),
}
impl From<rusqlite::Error> for ConversationSearchError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}
impl ConversationSearchError {
    pub(crate) fn reply(&self) -> (u16, &'static str) {
        match self {
            Self::Invalid(error) => (400, error),
            Self::Unsupported => (503, "search scope or mode unavailable"),
            _ => (503, "search unavailable"),
        }
    }
}
pub(crate) fn parse_options<'a>(
    pairs: &[(&'a str, &'a str)],
) -> Result<ConversationSearchOptions<'a>, ConversationSearchError> {
    use ConversationSearchError::*;
    let get = |key, default: &'a str| {
        pairs
            .iter()
            .find(|(k, v)| *k == key && !v.is_empty())
            .map(|(_, v)| *v)
            .unwrap_or(default)
    };
    let query = python_strip(get("q", ""));
    let source = python_strip(get("source", ""));
    let source = (!source.is_empty()).then(|| source.to_lowercase());
    let account = python_strip(get("account_ref", ""));
    if account.chars().count() > 128 {
        return Err(Invalid("invalid account_ref"));
    }
    let account = (!account.is_empty()).then_some(account);
    let limit = integer(get("limit", "100"))
        .map(|(negative, n)| if negative { 1 } else { n.clamp(1, 500) as i64 })
        .unwrap_or(100);
    let match_type = get("match_type", "all");
    if !matches!(match_type, "all" | "exact" | "fuzzy") {
        return Err(Invalid("invalid match_type"));
    }
    let (negative, offset) = integer(get("offset", "0")).ok_or(Invalid("invalid offset"))?;
    let offset = if negative {
        0
    } else {
        i64::try_from(offset).map_err(|_| Unsupported)?
    };
    let allowed: Vec<_> = get("conversation_ids", "")
        .split(',')
        .filter(|v| !v.is_empty())
        .collect();
    if allowed.len() > 100
        || allowed.iter().any(|id| {
            id.chars().count() > 128 || !id.chars().all(|c| alnum(c) || "_:-.".contains(c))
        })
    {
        return Err(Invalid("invalid conversation_ids"));
    }
    let scope = get("scope", "conversation");
    if !matches!(scope, "conversation" | "message") {
        return Err(Invalid("invalid scope"));
    }
    let mode = get("mode", if scope == "message" { "hybrid" } else { "text" });
    if !matches!(mode, "text" | "semantic" | "hybrid") {
        return Err(Invalid("invalid mode"));
    }
    if scope != "conversation" {
        return Err(Unsupported);
    }
    Ok(ConversationSearchOptions {
        query,
        source,
        account,
        limit,
        offset,
        allowed: allowed.into_iter().collect(),
        match_type,
    })
}
fn attachment_arm(
    snapshot: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    options: &ConversationSearchOptions<'_>,
    exact: &str,
    tokens: &str,
    download: bool,
) -> Result<bool, ConversationSearchError> {
    use ConversationSearchError::*;
    if !download {
        return Ok(false);
    }
    let matching = include_str!("conversation_search_attachment_match.sql");
    let exists: bool = snapshot.query_row(
        &format!("SELECT EXISTS({matching})"),
        params![
            owner.user_id(),
            exact,
            tokens,
            options.source,
            options.account
        ],
        |r| r.get(0),
    )?;
    if !exists {
        return Ok(false);
    }
    crate::search_relational_base_schema::search_catalog_observation::validate_current_attachment_extraction_catalogue(snapshot).map_err(|_|Unavailable)?;
    let invalid:bool=snapshot.query_row(&format!("WITH hit AS ({matching}) SELECT EXISTS(SELECT 1 FROM hit h WHERE
        NOT EXISTS(SELECT 1 FROM main.message_attachments ma WHERE ma.user_id=?1 COLLATE BINARY AND ma.source=h.source COLLATE BINARY AND ma.message_id=h.message_id COLLATE BINARY AND ma.idx=h.idx)
        OR NOT EXISTS(SELECT 1 FROM main.attachment_search_revision r WHERE r.user_id=?1 COLLATE BINARY AND r.source=h.source COLLATE BINARY AND r.message_id=h.message_id COLLATE BINARY AND r.idx=h.idx AND typeof(r.revision)='integer' AND r.revision>=0)
        OR (h.account_ref<>'' AND NOT EXISTS(SELECT 1 FROM main.provider_accounts p WHERE p.user_id=?1 COLLATE BINARY AND p.id=h.account_ref COLLATE BINARY AND p.enabled=1 AND p.can_read=1)))"),params![owner.user_id(),exact,tokens,options.source,options.account],|r|r.get(0))?;
    if invalid {
        return Err(Unavailable);
    }
    Ok(true)
}
#[derive(Debug)]
struct Hit {
    id: String,
    source: String,
    sender: String,
    identity: Option<String>,
    account: String,
    updated: f64,
    kind: String,
    message_id: Option<String>,
    body: Option<String>,
    received: Option<f64>,
    display: Option<String>,
    match_type: &'static str,
}
pub(crate) fn search_in_snapshot(
    snapshot: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    options: &ConversationSearchOptions<'_>,
    download: bool,
) -> Result<Value, ConversationSearchError> {
    use ConversationSearchError::*;
    let normalized = normalize_search_text(options.query);
    let Some(terms) = prepare_normalized_query(&normalized).map_err(|_| Unavailable)? else {
        return Ok(json!({"results":[],"scope":"conversation"}));
    };
    if terms.requires_unindexed() {
        return Err(Unsupported);
    }
    let tokens = json!(terms.tokens).to_string();
    let attachments = attachment_arm(
        snapshot,
        owner,
        options,
        &terms.exact_match,
        &tokens,
        download,
    )?;
    let mut hits = if options.match_type == "fuzzy" {
        Vec::new()
    } else {
        let mut stmt = snapshot.prepare(include_str!("conversation_search_exact.sql"))?;
        let rows = stmt
            .query_map(
                params![
                    owner.user_id(),
                    terms.exact_match,
                    tokens,
                    options.source,
                    options.account,
                    options.limit,
                    options.offset,
                    attachments
                ],
                |r| {
                    Ok(Hit {
                        id: r.get(0)?,
                        source: r.get(1)?,
                        sender: r.get(2)?,
                        identity: r.get(3)?,
                        account: r.get(4)?,
                        updated: r.get(5)?,
                        kind: r.get(6)?,
                        message_id: r.get(7)?,
                        body: r.get(8)?,
                        received: r.get(9)?,
                        display: r.get(10)?,
                        match_type: "exact",
                    })
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows
    };
    if options.match_type == "fuzzy"
        || (options.match_type == "all" && hits.len() < options.limit as usize)
    {
        let additional = fuzzy::rank(
            snapshot,
            owner,
            options,
            &terms,
            &tokens,
            attachments,
            &hits,
        )?;
        hits.extend(additional);
    }
    let ids = json!(hits.iter().map(|h| h.id.as_str()).collect::<Vec<_>>()).to_string();
    let mut latest = BTreeMap::new();
    let mut stmt=snapshot.prepare("SELECT conversation_id,message_id,body,received_at FROM (
      SELECT conversation_id,message_id,body,received_at,ROW_NUMBER() OVER(PARTITION BY conversation_id ORDER BY received_at DESC,rowid DESC) AS rn
      FROM main.messages WHERE user_id=?1 AND deleted_at IS NULL AND conversation_id IN(SELECT value FROM json_each(?2))) WHERE rn=1")?;
    for row in stmt.query_map(params![owner.user_id(), ids], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, f64>(3)?,
        ))
    })? {
        let (id, mid, body, received) = row?;
        if !received.is_finite() || latest.insert(id, (mid, body, received)).is_some() {
            return Err(Unavailable);
        }
    }
    let mut unread = BTreeMap::new();
    let mut stmt=snapshot.prepare("SELECT conversation_id,COUNT(*) FROM main.messages WHERE user_id=?1 AND deleted_at IS NULL AND seen_at IS NULL AND conversation_id IN(SELECT value FROM json_each(?2)) GROUP BY conversation_id")?;
    for row in stmt.query_map(params![owner.user_id(), ids], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
    })? {
        let (id, n) = row?;
        if n < 0 || unread.insert(id, n).is_some() {
            return Err(Unavailable);
        }
    }
    let mut result = Vec::new();
    let mut seen = BTreeSet::new();
    for h in hits {
        if !seen.insert(h.id.clone()) || !h.updated.is_finite() {
            return Err(Unavailable);
        }
        // Legacy allow-list filtering is after page ranking, no replacement.
        if !options.allowed.is_empty() && !options.allowed.contains(h.id.as_str()) {
            continue;
        }
        let (mid, body, at) = match h.kind.as_str() {
            "contact" => latest
                .get(&h.id)
                .map(|(id, body, time)| (id.as_str(), body.as_str(), *time))
                .unwrap_or(("", "", h.updated)),
            "message" => {
                let (Some(mid), Some(body), Some(at)) =
                    (h.message_id.as_deref(), h.body.as_deref(), h.received)
                else {
                    return Err(Unavailable);
                };
                (mid, body, at)
            }
            _ => return Err(Unavailable),
        };
        if !at.is_finite() {
            return Err(Unavailable);
        }
        let policy = ReadStore::workspace_policy_for_conversation_id_in_snapshot(
            owner,
            &h.id,
            ReadCapabilityFact::Enabled,
            snapshot,
        )
        .map_err(|_| Unavailable)?;
        if policy["conversation_id"] != h.id
            || policy["source"] != h.source
            || policy["account_ref"] != h.account
        {
            return Err(Unavailable);
        }
        result.push(json!({"id":h.id,"source":h.source,"sender":h.sender,"identity_id":h.identity,"display_name":h.display,"account_ref":h.account,
            "preview":body.chars().take(300).collect::<String>(),"unread_count":unread.get(&h.id).copied().unwrap_or(0),"last_at":if at==0.{h.updated}else{at},
            "match_message_id":mid,"match_body":body.chars().take(500).collect::<String>(),"match_type":h.match_type,"match_field":h.kind,"analysis_policy":policy}));
    }
    Ok(json!({"results":result,"scope":"conversation"}))
}

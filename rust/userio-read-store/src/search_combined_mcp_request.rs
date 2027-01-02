//! Private parser for userio.channels.search. The direct-owner read admission
//! currently binds GET targets only. These parsed options are NOT admission,
//! and no production MCP response or new authority constructor is supplied.
use super::{CombinedPrivatePage, ReadStore, VerifiedAttachmentRead};
use crate::search_request_params::{alnum, integer, python_strip};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

const TOOL: &str = "userio.channels.search";

#[derive(Debug, PartialEq, Eq)]
enum McpRequestError {
    Invalid(&'static str),
    Unsupported,
}

#[derive(Debug, PartialEq, Eq)]
struct McpSearchOptions {
    scope: String,
    mode: String,
    match_type: String,
    conversation_ids: Vec<String>,
    conversation_id: String,
    message_id: String,
    account_ref: String,
    source: Option<String>,
    ignored: BTreeSet<String>,
    text: String,
    offset: i64,
    limit: i64,
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::Number(v) => v.as_f64().is_some_and(|n| n != 0.0),
        Value::String(v) => !v.is_empty(),
        Value::Array(v) => !v.is_empty(),
        Value::Object(v) => !v.is_empty(),
    }
}

// Python's scalar str coercions used by this supported slice. Complex or
// floating-point textual reprs are deliberately unsupported, not approximated.
fn scalar_text(value: &Value) -> Result<String, McpRequestError> {
    Ok(match value {
        Value::String(v) => v.clone(),
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(v) if v.is_i64() || v.is_u64() => v.to_string(),
        _ => return Err(McpRequestError::Unsupported),
    })
}

fn text_default(
    args: &Map<String, Value>,
    name: &str,
    default: &str,
) -> Result<String, McpRequestError> {
    match args.get(name).filter(|v| truthy(v)) {
        Some(value) => Ok(python_strip(&scalar_text(value)?).to_owned()),
        None => Ok(default.to_owned()),
    }
}

fn numeric(
    args: &Map<String, Value>,
    name: &str,
    default: u64,
    reason: &'static str,
) -> Result<(bool, u64), McpRequestError> {
    const SAT: u64 = i64::MAX as u64 + 1;
    let Some(value) = args.get(name).filter(|v| truthy(v)) else {
        return Ok((false, default));
    };
    let parsed = match value {
        Value::Bool(v) => Some((false, if *v { 1 } else { 0 })),
        Value::String(v) => integer(v),
        Value::Number(v) => {
            if let Some(n) = v.as_i64() {
                Some((n < 0, n.unsigned_abs()))
            } else if let Some(n) = v.as_u64() {
                Some((false, n.min(SAT)))
            } else {
                v.as_f64()
                    .filter(|n| n.is_finite())
                    .map(|n| (n < 0.0, (n.abs().trunc() as u64).min(SAT)))
            }
        }
        _ => None,
    };
    parsed.ok_or(McpRequestError::Invalid(reason))
}

fn parse_mcp_request(tool: &str, args: &Value) -> Result<McpSearchOptions, McpRequestError> {
    use McpRequestError::Invalid;
    if tool != TOOL {
        return Err(McpRequestError::Unsupported);
    }
    let args = args.as_object().ok_or(McpRequestError::Unsupported)?;
    // Both actual direct MCP dispatchers validate ignored_chats before
    // channel and before normalize_search_arguments.
    let mut ignored = BTreeSet::new();
    if let Some(value) = args.get("ignored_chats") {
        let values = value.as_array().filter(|v| v.len() <= 100).ok_or(Invalid(
            "ignored_chats must be an array of at most 100 chat ids",
        ))?;
        for entry in values {
            let item = entry
                .as_str()
                .map(python_strip)
                .filter(|s| !s.is_empty())
                .ok_or(Invalid("ignored_chats must contain non-empty chat ids"))?;
            ignored.insert(item.to_owned());
        }
    }
    let source = match args.get("channel") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let value = python_strip(value.as_str().ok_or(Invalid("channel must be a string"))?);
            (!value.is_empty()).then(|| value.to_owned())
        }
    };
    let scope = text_default(args, "scope", "conversation")?;
    if !matches!(scope.as_str(), "conversation" | "message") {
        return Err(Invalid("invalid scope"));
    }
    let mode = text_default(
        args,
        "mode",
        if scope == "message" { "hybrid" } else { "text" },
    )?;
    if !matches!(mode.as_str(), "text" | "semantic" | "hybrid") {
        return Err(Invalid("invalid mode"));
    }
    let match_type = text_default(args, "match_type", "all")?;
    if !matches!(match_type.as_str(), "all" | "exact" | "fuzzy") {
        return Err(Invalid("invalid match_type"));
    }
    let mut conversation_ids = Vec::new();
    if let Some(value) = args.get("conversation_ids").filter(|v| truthy(v)) {
        let items: Vec<String> = match value {
            Value::String(v) => v
                .split(',')
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
                .collect(),
            Value::Array(v) => v.iter().map(scalar_text).collect::<Result<_, _>>()?,
            _ => return Err(Invalid("conversation_ids must be a list")),
        };
        for item in &items {
            let item = python_strip(item);
            if item.is_empty() {
                continue;
            }
            if item.chars().count() > 128
                || !item
                    .chars()
                    .all(|c| alnum(c) || matches!(c, '_' | ':' | '-' | '.'))
            {
                return Err(Invalid("invalid conversation id"));
            }
            conversation_ids.push(item.to_owned());
        }
        if conversation_ids.len() > 100 {
            return Err(Invalid("at most 100 conversation ids are allowed"));
        }
    }
    let conversation_id = text_default(args, "conversation_id", "")?;
    if conversation_id.chars().count() > 128 {
        return Err(Invalid("invalid conversation_id"));
    }
    let message_id = text_default(args, "message_id", "")?;
    if message_id.chars().count() > 256 {
        return Err(Invalid("invalid message_id"));
    }
    let account_ref = text_default(args, "account_ref", "")?;
    if account_ref.chars().count() > 128 {
        return Err(Invalid("invalid account_ref"));
    }
    let (neg, magnitude) = numeric(args, "offset", 0, "invalid offset")?;
    let (limit_neg, limit_mag) = numeric(
        args,
        "limit",
        if scope == "message" { 50 } else { 100 },
        "invalid limit",
    )?;
    let offset = if neg {
        0
    } else {
        i64::try_from(magnitude).map_err(|_| McpRequestError::Unsupported)?
    };
    let limit = if limit_neg {
        1
    } else {
        limit_mag.clamp(1, if scope == "message" { 200 } else { 100 }) as i64
    };
    let text = if args.get("query").is_some_and(truthy) {
        text_default(args, "query", "")?
    } else {
        text_default(args, "search", "")?
    };
    if text.is_empty() && conversation_id.is_empty() && message_id.is_empty() {
        return Err(Invalid(
            "search requires query, conversation_id or message_id",
        ));
    }
    Ok(McpSearchOptions {
        scope,
        mode,
        match_type,
        conversation_ids,
        conversation_id,
        message_id,
        account_ref,
        source,
        ignored,
        text,
        offset,
        limit,
    })
}

impl McpSearchOptions {
    /// Pure comparison only. An independently observed blocked-chat set is
    /// mandatory, never inferred as empty from the absence of a caller field.
    /// This does not grant access or construct a VerifiedAttachmentRead.
    fn matches_combined_fact(
        &self,
        store: &ReadStore,
        fact: &VerifiedAttachmentRead<'_, '_>,
        page: &CombinedPrivatePage<'_, '_, '_, '_>,
        observed_ignored: &BTreeSet<String>,
    ) -> bool {
        self.mode == "text"
            && self.match_type == "exact"
            && self.matches_exact_candidate_fact(store, fact, page, observed_ignored)
    }

    /// The exact candidate subplan is identical for the legacy text and
    /// unconfigured hybrid branches before any fuzzy/semantic work.
    fn matches_exact_candidate_fact(
        &self,
        store: &ReadStore,
        fact: &VerifiedAttachmentRead<'_, '_>,
        page: &CombinedPrivatePage<'_, '_, '_, '_>,
        observed_ignored: &BTreeSet<String>,
    ) -> bool {
        let ids = if self.conversation_ids.is_empty() {
            None
        } else {
            Some(
                self.conversation_ids
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
            )
        };
        page.matches(store, fact)
            && fact.capabilities.read
            && fact.capabilities.download
            && self.scope == "message"
            && self.message_id.is_empty()
            && self.conversation_id.is_empty()
            && !self.text.is_empty()
            && self.text == fact.query
            && self.source.as_deref() == fact.scope.source
            && (!self.account_ref.is_empty()).then_some(self.account_ref.as_str())
                == fact.scope.account_ref
            && ids.as_deref() == fact.scope.conversation_ids
            && self.offset == fact.offset
            && self.limit == fact.limit
            && &self.ignored == observed_ignored
    }
}

/// Actual primary caller, after both retained credential observations.
pub(crate) struct PrimaryExactPage {
    pub(crate) results: Vec<Value>,
    pub(crate) offset: i64,
    pub(crate) limit: i64,
    pub(crate) scope: Vec<String>,
    pub(crate) semantic_reason: &'static str,
    pub(crate) scope_name: &'static str,
    pub(crate) mode_used: &'static str,
}

#[path = "search_literal_id_lookup.rs"]
mod literal_id_lookup;
pub(crate) use literal_id_lookup::LiteralIdError;
#[path = "search_exact_conversation_lookup.rs"]
mod exact_conversation_lookup;

pub(crate) fn primary_is_conversation_text(args: &Value) -> Result<bool, ()> {
    let opts = parse_mcp_request(TOOL, args).map_err(|_| ())?;
    Ok(opts.scope == "conversation"
        && opts.conversation_id.is_empty()
        && opts.message_id.is_empty())
}
pub(crate) fn primary_exact_conversation_page(
    store: &ReadStore,
    owner: &crate::AdmittedOwner<'_>,
    capabilities: crate::verified_read_admission::VerifiedCapabilityMask,
    args: &Value,
) -> Result<PrimaryExactPage, ()> {
    let opts = parse_mcp_request(TOOL, args).map_err(|_| ())?;
    exact_conversation_lookup::exact_conversation_page(store, owner, capabilities, &opts)
}

pub(crate) fn primary_is_literal_id(args: &Value) -> Result<bool, ()> {
    let opts = parse_mcp_request(TOOL, args).map_err(|_| ())?;
    Ok(!opts.conversation_id.is_empty() || !opts.message_id.is_empty())
}
pub(crate) fn primary_literal_id_page(
    store: &ReadStore,
    owner: &crate::AdmittedOwner<'_>,
    args: &Value,
) -> Result<PrimaryExactPage, LiteralIdError> {
    let opts = parse_mcp_request(TOOL, args).map_err(|_| LiteralIdError::Unavailable)?;
    literal_id_lookup::lookup_page(store, owner, &opts)
}

pub(crate) fn primary_exact_page(
    store: &ReadStore,
    owner: &crate::AdmittedOwner<'_>,
    capabilities: crate::verified_read_admission::VerifiedCapabilityMask,
    args: &Value,
) -> Result<PrimaryExactPage, ()> {
    let opts = parse_mcp_request(TOOL, args).map_err(|_| ())?;
    if opts.scope != "message"
        || !matches!(opts.mode.as_str(), "text" | "hybrid")
        || !matches!(opts.match_type.as_str(), "exact" | "all")
        || !opts.message_id.is_empty()
        || !opts.conversation_id.is_empty()
        || opts.text.is_empty()
    {
        return Err(());
    }
    if !capabilities.read || !capabilities.download {
        return Err(());
    }
    let ids = opts
        .conversation_ids
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    let fact = VerifiedAttachmentRead {
        owner,
        scope: crate::search_exact_page::ExactTextScope {
            source: opts.source.as_deref(),
            account_ref: (!opts.account_ref.is_empty()).then_some(opts.account_ref.as_str()),
            conversation_ids: (!ids.is_empty()).then_some(ids.as_slice()),
        },
        capabilities,
        query: &opts.text,
        offset: opts.offset,
        limit: opts.limit,
    };
    let page = store
        .complete_private_combined_exact_page(&fact)
        .map_err(|_| ())?;
    if !opts.matches_exact_candidate_fact(store, &fact, &page, &opts.ignored) {
        return Err(());
    }
    let super::CombinedPageOutcome::Complete { results, .. } = page.outcome() else {
        return Err(());
    };
    // The existing legacy branch skips fuzzy only when the exact page is
    // full, before applying ignored chats. Never call a partial exact page
    // a completed all-mode search.
    if opts.match_type == "all" && results.len() as i64 != opts.limit {
        return Err(());
    }
    let semantic_reason = if opts.mode == "hybrid" {
        "not_configured"
    } else {
        "not_requested"
    };
    let results = results
        .iter()
        .filter(|hit| {
            !hit.get("conversation_id")
                .and_then(Value::as_str)
                .is_some_and(|id| opts.ignored.contains(id))
        })
        .cloned()
        .collect();
    Ok(PrimaryExactPage {
        results,
        offset: opts.offset,
        limit: opts.limit,
        scope: opts.conversation_ids.clone(),
        semantic_reason,
        scope_name: "message",
        mode_used: "text",
    })
}

/// Actual direct HTTP caller has independently verified the same-store
/// owner and exact ordered GET query. Reuse the combined exact page, never
/// infer MCP admission from HTTP or expose unproven attachment candidates.
pub(crate) fn direct_exact_page(
    store:&ReadStore,
    prepared:&crate::search_request_params::PreparedTextMessageSearch<'_,'_>,
    capabilities:crate::verified_read_admission::VerifiedCapabilityMask,
)->Result<Vec<Value>,()>{
    if !capabilities.read||!capabilities.download{return Err(());}
    let fact=VerifiedAttachmentRead{
        owner:prepared.owner,scope:crate::search_exact_page::ExactTextScope{
            source:prepared.source.as_deref(),account_ref:prepared.account_ref,
            conversation_ids:prepared.conversation_ids.as_deref(),
        },capabilities,query:prepared.text,offset:prepared.offset,limit:i64::from(prepared.limit),
    };
    let page=store.complete_private_combined_exact_page(&fact).map_err(|_|())?;
    if !page.matches(store,&fact)||page.offset()!=prepared.offset||page.limit()!=i64::from(prepared.limit){return Err(());}
    let super::CombinedPageOutcome::Complete{results,..}=page.outcome()else{return Err(());};
    Ok(results.clone())
}

#[cfg(test)]
#[path = "search_combined_mcp_request_tests.rs"]
mod tests;

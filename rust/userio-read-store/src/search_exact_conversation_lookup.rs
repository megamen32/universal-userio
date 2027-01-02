//! Actual exact conversation-collapsed text search on one retained snapshot.
//! Global priority/offset is determined before post-filtered allowed/ignored
//! IDs. Current body/contact and revision-backed attachment evidence are
//! mandatory for every selected result, never a partial successful page.
use super::super::super::{ScopedCombinedExactCandidate, VerifiedAttachmentRead};
use super::{
    literal_id_lookup::{permitted, CONTACT_NAME, DISPLAY},
    McpSearchOptions, PrimaryExactPage,
};
use crate::{
    search_exact_page::{ExactTextCandidate, ExactTextScope},
    verified_read_admission::VerifiedCapabilityMask,
    AdmittedOwner, ReadStore,
};
use rusqlite::params;
use serde_json::{json, Value};
use userio_core::{
    search_normalized_terms::prepare_normalized_query, search_raw_normalize::normalize_search_text,
};

struct Selected {
    document: i64,
    kind: String,
    id: String,
    source: String,
    sender: String,
    identity: Option<String>,
    account: String,
    updated: f64,
    rowid: Option<i64>,
    message: Option<String>,
    body: Option<String>,
    message_sender: Option<String>,
    message_source: Option<String>,
    message_conversation: Option<String>,
    received: Option<f64>,
    deleted: Option<f64>,
    latest_message: Option<String>,
    latest_body: Option<String>,
    latest_at: Option<f64>,
    display: Option<String>,
    contact_text: String,
    unread: i64,
}

fn page_meta(opts: &McpSearchOptions, results: Vec<Value>) -> PrimaryExactPage {
    PrimaryExactPage {
        results,
        offset: opts.offset,
        limit: opts.limit,
        scope: opts.conversation_ids.clone(),
        semantic_reason: "",
        scope_name: "conversation",
        mode_used: "text",
    }
}

pub(super) fn exact_conversation_page(
    store: &ReadStore,
    owner: &AdmittedOwner<'_>,
    capabilities: VerifiedCapabilityMask,
    opts: &McpSearchOptions,
) -> Result<PrimaryExactPage, ()> {
    if !capabilities.read
        || opts.scope != "conversation"
        || opts.mode != "text"
        || !matches!(opts.match_type.as_str(), "exact" | "all")
        || opts.text.is_empty()
    {
        return Err(());
    }
    // Same legacy conversation search normalization and 256-codepoint cap.
    let normalized: String = normalize_search_text(&opts.text)
        .chars()
        .take(256)
        .collect();
    if normalized.chars().count() < 2 {
        return Ok(page_meta(opts, vec![]));
    }
    let Some(terms) = prepare_normalized_query(&normalized).map_err(|_| ())? else {
        return Ok(page_meta(opts, vec![]));
    };
    if terms.requires_unindexed() {
        return Err(());
    }
    let snapshot = store.connection.unchecked_transaction().map_err(|_| ())?;
    if !snapshot.is_readonly("main").map_err(|_| ())?
        || !snapshot
            .query_row("PRAGMA query_only", [], |r| r.get::<_, bool>(0))
            .map_err(|_| ())?
    {
        return Err(());
    }
    crate::search_relational_base_schema::search_catalog_observation::validate_current_lexical_catalogue(&snapshot).map_err(|_|())?;
    let attachment_arm = if capabilities.download {
        include_str!("search_conversation_exact_attachment_arm.sql")
    } else {
        ""
    };
    let sql = include_str!("search_conversation_exact.sql")
        .replace("{ATTACHMENT_ARM}", attachment_arm)
        .replace("{DISPLAY}", DISPLAY)
        .replace("{CONTACT_NAME}", CONTACT_NAME);
    let account = (!opts.account_ref.is_empty()).then_some(opts.account_ref.as_str());
    let selected = {
        let mut stmt = snapshot.prepare(&sql).map_err(|_| ())?;
        let rows = stmt
            .query_map(
                params![
                    owner.user_id(),
                    terms.exact_match,
                    json!(terms.tokens).to_string(),
                    opts.source,
                    account,
                    opts.limit,
                    opts.offset
                ],
                |r| {
                    Ok(Selected {
                        document: r.get(0)?,
                        kind: r.get(1)?,
                        id: r.get(2)?,
                        source: r.get(3)?,
                        sender: r.get(4)?,
                        identity: r.get(5)?,
                        account: r.get(6)?,
                        updated: r.get(7)?,
                        rowid: r.get(8)?,
                        message: r.get(9)?,
                        body: r.get(10)?,
                        message_sender: r.get(11)?,
                        message_source: r.get(12)?,
                        message_conversation: r.get(13)?,
                        received: r.get(14)?,
                        deleted: r.get(15)?,
                        latest_message: r.get(16)?,
                        latest_body: r.get(17)?,
                        latest_at: r.get(18)?,
                        display: r.get(19)?,
                        contact_text: r.get(20)?,
                        unread: r.get(21)?,
                    })
                },
            )
            .map_err(|_| ())?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(|_| ())?
    };
    if selected.len() as i64 > opts.limit
        || (opts.match_type == "all" && selected.len() as i64 != opts.limit)
    {
        return Err(());
    }
    let fact = VerifiedAttachmentRead {
        owner,
        capabilities,
        scope: ExactTextScope {
            source: opts.source.as_deref(),
            account_ref: account,
            conversation_ids: None,
        },
        query: &normalized,
        offset: opts.offset,
        limit: opts.limit,
    };
    let matches = |raw: &str| {
        let live = normalize_search_text(raw);
        terms.tokens.iter().all(|term| live.contains(*term))
    };
    let mut pending = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for row in &selected {
        if row.document <= 0
            || row.id.is_empty()
            || row.source.is_empty()
            || !seen.insert(row.id.as_str())
            || !row.updated.is_finite()
            || row.latest_at.is_some_and(|v| !v.is_finite())
            || row.unread < 0
        {
            return Err(());
        }
        match row.kind.as_str() {
            "contact" => {
                if row.rowid.is_some() || !matches(&row.contact_text) {
                    return Err(());
                }
            }
            "message" => {
                let (Some(rowid), Some(message), Some(body), Some(sender), Some(received)) = (
                    row.rowid,
                    row.message.as_ref(),
                    row.body.as_ref(),
                    row.message_sender.as_ref(),
                    row.received,
                ) else {
                    return Err(());
                };
                if message.is_empty()
                    || !received.is_finite()
                    || row.deleted.is_some()
                    || row.message_source.as_deref() != Some(row.source.as_str())
                    || row.message_conversation.as_deref() != Some(row.id.as_str())
                {
                    return Err(());
                }
                if !matches(&format!("{body} {sender}")) {
                    if !capabilities.download {
                        return Err(());
                    }
                    pending.push(ScopedCombinedExactCandidate {
                        store,
                        fact: &fact,
                        locator: ExactTextCandidate {
                            document_id: row.document,
                            conversation_id: row.id.clone(),
                            message_rowid: rowid,
                            message_id: message.clone(),
                            received_at: Some(received),
                            source: row.source.clone(),
                            account_ref: row.account.clone(),
                        },
                    });
                }
            }
            _ => return Err(()),
        }
    }
    if !pending.is_empty() {
        let refs = pending.iter().collect::<Vec<_>>();
        let (_, extracted) = store
            .current_attachment_index_evidence(&snapshot, &fact, &terms, &refs)
            .map_err(|_| ())?;
        if extracted.len() != pending.len() {
            return Err(());
        }
    }
    let results=selected.into_iter().filter(|row|permitted(opts,&row.id)).map(|row|{
        let contact=row.kind=="contact";
        let (mid,body,at)=if contact{(row.latest_message,row.latest_body,row.latest_at)}else{(row.message,row.body,row.received)};
        let body=body.unwrap_or_default();
        json!({"id":row.id,"source":row.source,"sender":row.sender,"identity_id":row.identity,
            "display_name":row.display,"account_ref":row.account,"preview":body.chars().take(300).collect::<String>(),
            "unread_count":row.unread,"last_at":at.filter(|v|*v!=0.0).unwrap_or(row.updated),
            "match_message_id":mid.unwrap_or_default(),"match_body":body.chars().take(500).collect::<String>(),
            "match_type":"exact","match_field":if contact{"contact"}else{"message"}})
    }).collect();
    snapshot.commit().map_err(|_| ())?;
    Ok(page_meta(opts, results))
}

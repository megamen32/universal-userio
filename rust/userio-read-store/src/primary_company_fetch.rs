//! Actual company-knowledge fetch: nested exact stored hit, then current
//! workspace policy and eligible incoming message, never extracted media text.
use super::super::configured_search_admission::{primary_exact_mcp_search, TextCoverageCache};
use super::{
    current_time, read_gate, unavailable, AdmittedOwner, NativeReadReply, PrimaryPrincipalPair,
    PrimaryReadTool, ReadStore,
};
use crate::{
    secretary_schema_migration::workspace_secretary_base_schema::validate_workspace,
    workspace_chat_policy::ReadCapabilityFact,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

fn not_found() -> Value {
    json!({"ok":false,"error":"not found"})
}

fn decode(id: &str) -> Option<[String; 4]> {
    if id.is_empty() || id.chars().count() > 2048 {
        return None;
    }
    let bytes = URL_SAFE_NO_PAD.decode(id.trim_end_matches('=')).ok()?;
    let fields: [String; 4] = serde_json::from_slice(&bytes).ok()?;
    (!fields[0].is_empty() && !fields[2].is_empty() && !fields[3].is_empty()).then_some(fields)
}

pub(super) fn fetch(
    store: &ReadStore,
    cache: &std::cell::RefCell<TextCoverageCache>,
    pair: &PrimaryPrincipalPair<'_, '_>,
    arguments: &Value,
) -> Result<Value, NativeReadReply> {
    let tool = PrimaryReadTool::CompanyFetch;
    let nested = PrimaryReadTool::ExactCombinedSearch;
    let owner_id = pair.current_owner(store, current_time()?, Some(tool))?;
    if pair.current_exact_search_owner(store, nested)? != owner_id {
        return Err(unavailable());
    }
    let Some(id) = arguments["id"].as_str() else {
        return Ok(not_found());
    };
    let Some([source, account, conversation, message]) = decode(id) else {
        return Ok(not_found());
    };
    let found = primary_exact_mcp_search(
        store,
        cache,
        pair,
        nested,
        &json!({
            "message_id":message,"scope":"message","account_ref":account,
            "conversation_ids":[conversation]
        }),
    );
    let Ok(found) = found else {
        return Ok(not_found());
    };
    if found["ok"] != true {
        return Ok(not_found());
    }
    let Some(row) = found["results"].as_array().and_then(|rows| {
        rows.iter().find(|r| {
            r["source"].as_str() == Some(source.as_str())
                && r["conversation_id"].as_str() == Some(conversation.as_str())
                && r["account_ref"].as_str().unwrap_or("") == account
                && r["message_id"].as_str() == Some(message.as_str())
        })
    }) else {
        return Ok(not_found());
    };
    if !store
        .connection
        .is_readonly("main")
        .map_err(|_| unavailable())?
    {
        return Err(unavailable());
    }
    let snapshot = store
        .connection
        .unchecked_transaction()
        .map_err(|_| unavailable())?;
    let outcome = (|| {
        if pair.current_owner(store, current_time()?, Some(tool))? != owner_id
            || pair.current_exact_search_owner(store, nested)? != owner_id
            || !read_gate(&snapshot, &owner_id)?
        {
            return Ok(not_found());
        }
        let owner = AdmittedOwner::from_admission(&owner_id).ok_or_else(unavailable)?;
        validate_workspace(&snapshot).map_err(|_| unavailable())?;
        let policy = ReadStore::workspace_policy_for_conversation_id_in_snapshot(
            &owner,
            &conversation,
            ReadCapabilityFact::Enabled,
            &snapshot,
        )
        .map_err(|_| unavailable())?;
        if policy["allowed"] != true {
            return Ok(not_found());
        }
        let current:Option<String>=snapshot.query_row(
            "SELECT m.body FROM main.workspace_events e
             JOIN main.messages m ON m.user_id=e.user_id AND m.source=e.source AND m.message_id=e.message_id AND m.conversation_id=e.conversation_id
             JOIN main.conversations c ON c.user_id=m.user_id AND c.id=m.conversation_id AND c.source=m.source
             WHERE e.user_id=?1 AND e.source=?2 AND e.conversation_id=?3 AND e.message_id=?4
               AND e.eligible=1 AND m.direction='incoming' AND m.deleted_at IS NULL
               AND COALESCE(c.account_ref,'')=?5",
            params![owner_id,source,conversation,message,account],|r|r.get(0)
        ).optional().map_err(|_|unavailable())?;
        let Some(body) = current else {
            return Ok(not_found());
        };
        let title = ["display_name", "sender", "source"]
            .iter()
            .find_map(|k| row[*k].as_str().filter(|v| !v.is_empty()))
            .unwrap_or(&source);
        Ok(
            json!({"id":id,"title":title,"text":body,"url":row["deep_link"],"metadata":{"source":source,"received_at":row["received_at"]}}),
        )
    })();
    snapshot.rollback().map_err(|_| unavailable())?;
    if pair.current_owner(store, current_time()?, Some(tool))? != owner_id
        || pair.current_exact_search_owner(store, nested)? != owner_id
        || !read_gate(&store.connection, &owner_id)?
    {
        return Err(unavailable());
    }
    outcome
}

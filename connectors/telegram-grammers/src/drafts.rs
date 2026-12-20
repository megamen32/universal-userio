use crate::store::rows;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

fn parse(value: &Value) -> rusqlite::Result<Value> {
    serde_json::from_str(value.as_str().unwrap_or("{}")).map_err(|_| rusqlite::Error::InvalidQuery)
}

fn sorted_json(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let sorted: std::collections::BTreeMap<_,_> = map.iter().collect();
            format!("{{{}}}", sorted.into_iter().map(|(k,v)| format!("{}:{}",json!(k),sorted_json(v))).collect::<Vec<_>>().join(","))
        }
        Value::Array(items) => format!("[{}]",items.iter().map(sorted_json).collect::<Vec<_>>().join(",")),
        _ => value.to_string(),
    }
}

pub fn read(conn: &Connection, user: &str, chat: &str) -> rusqlite::Result<Vec<Value>> {
    let mut drafts = rows(conn,"SELECT id,body,status,outbox_receipt,created_at,sending_at,delivery_state,delivery_attempts,delivery_next_check_at,delivery_last_checked_at,delivery_reason,delivery_evidence_json FROM drafts WHERE user_id=?1 AND conversation_id=?2 ORDER BY created_at", &[&user,&chat])?;
    for draft in &mut drafts {
        let id = draft["id"].as_str().ok_or(rusqlite::Error::InvalidQuery)?.to_owned();
        draft["delivery_evidence"] = parse(&draft["delivery_evidence_json"])?;
        draft.as_object_mut().unwrap().remove("delivery_evidence_json");
        let mut events = rows(conn,"SELECT checked_at,automatic,previous_status,previous_delivery_state,new_status,new_delivery_state,resolution,reason,evidence_json FROM draft_delivery_reconciliation_events WHERE user_id=?1 AND draft_id=?2 ORDER BY event_id DESC LIMIT 20", &[&user,&id])?;
        for event in &mut events {
            event["automatic"] = json!(event["automatic"].as_i64().unwrap_or(0)!=0);
            event["evidence"] = parse(&event["evidence_json"])?;
            event.as_object_mut().unwrap().remove("evidence_json");
        }
        draft["delivery_history"] = json!(events);
        draft["outbox_receipt"] = json!(draft["outbox_receipt"].as_str().unwrap_or(""));
        draft["delivery_state"] = json!(draft["delivery_state"].as_str().unwrap_or(""));
        draft["sent"] = json!(draft["status"] == "approved" && draft["delivery_state"] != "scheduled");
        draft["reply_to"] = Value::Null;
        draft["context_status"] = json!("unknown");
        let snapshot: Option<String> = conn.query_row("SELECT context_json FROM draft_context_snapshots WHERE user_id=?1 AND conversation_id=?2 AND draft_id=?3", params![user,chat,id], |r| r.get(0)).optional()?;
        if let Some(snapshot) = snapshot {
            let saved: Value = serde_json::from_str(&snapshot).map_err(|_| rusqlite::Error::InvalidQuery)?;
            let source = saved["source"].as_str().ok_or(rusqlite::Error::InvalidQuery)?;
            let message = saved["message_id"].as_str().ok_or(rusqlite::Error::InvalidQuery)?;
            draft["reply_to"] = json!({"source":saved["source"],"message_id":saved["message_id"],"body":saved["body"],"received_at":saved["received_at"]});
            let anchor = rows(conn,"SELECT source,message_id,body,direction,received_at,edited_at,deleted_at FROM messages WHERE user_id=?1 AND conversation_id=?2 AND source=?3 AND message_id=?4", &[&user,&chat,&source,&message])?;
            let latest = rows(conn,"SELECT source,message_id,body,direction,received_at,edited_at FROM messages WHERE user_id=?1 AND conversation_id=?2 AND deleted_at IS NULL ORDER BY received_at DESC,rowid DESC LIMIT 1", &[&user,&chat])?;
            let status = if let Some(anchor) = anchor.first().filter(|a| a["deleted_at"].is_null()) {
                let serialized = sorted_json(&json!([anchor,latest.first()]));
                let digest: String = Sha256::digest(serialized).iter().map(|b| format!("{b:02x}")).collect();
                if saved["fingerprint"] == digest { "current" } else { "stale" }
            } else { "stale" };
            draft["context_status"] = json!(status);
        }
    }
    Ok(drafts)
}

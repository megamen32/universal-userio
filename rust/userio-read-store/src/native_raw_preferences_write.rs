//! Exact existing direct REST capability preference writes, not sender
//! authority. Full JSON patch, same retained reader/writer, and readback.
use super::{
    raw_http_head::PendingPrimaryMcp,
    workspace_claim::{clock, read_credential, same_writer_credential},
    NativeReadReply,
};
use crate::{
    auth_startup_config::SelectedAuthStartup,
    owner_read_router::{observed_direct_capabilities, validate_preference_schema},
    ReadStore,
};
use rusqlite::{params, Connection, TransactionBehavior};
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn reply(status: u16, error: &str) -> NativeReadReply {
    NativeReadReply {
        status,
        body: json!({"error":error}),
    }
}
fn unavailable() -> NativeReadReply {
    reply(503, "capability writer unavailable")
}
fn truth(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::Number(v) => v.as_f64().is_some_and(|n| n != 0.0),
        Value::String(v) => !v.is_empty(),
        Value::Array(v) => !v.is_empty(),
        Value::Object(v) => !v.is_empty(),
    }
}
fn patch(path: &str, body: &Value) -> Result<BTreeMap<&'static str, bool>, NativeReadReply> {
    let obj = body
        .as_object()
        .ok_or_else(|| reply(400, "JSON object required"))?;
    let mut result = BTreeMap::new();
    if path == "/v1/preferences/ai" {
        if obj.len() != 1 || !obj.contains_key("paused") {
            return Err(reply(400, "paused boolean required"));
        }
        let paused = obj
            .get("paused")
            .and_then(Value::as_bool)
            .ok_or_else(|| reply(400, "paused must be a boolean"))?;
        result.insert("automatic_ai_paused", paused);
        return Ok(result);
    }
    if path == "/v1/preferences/reading" {
        let enabled = obj
            .get("auto_read")
            .and_then(Value::as_bool)
            .ok_or_else(|| reply(400, "auto_read must be a boolean"))?;
        result.insert("auto_read", enabled);
        return Ok(result);
    }
    if path == "/v1/preferences/send" {
        let v = obj.get("enabled").is_some_and(truth);
        result.insert("capability:send", v);
        result.insert("send_enabled", v);
        return Ok(result);
    }
    let updates = match obj.get("capabilities") {
        Some(v) => v
            .as_object()
            .ok_or_else(|| reply(400, "capabilities must be an object"))?,
        None => obj,
    };
    for (name, value) in updates {
        let key = match name.as_str() {
            "read" => "capability:read",
            "subscribe" => "capability:subscribe",
            "download" => "capability:download",
            "send" => "capability:send",
            _ => return Err(reply(400, &format!("unknown user capability: {name}"))),
        };
        result.insert(key, truth(value));
        if name == "send" {
            result.insert("send_enabled", truth(value));
        }
    }
    Ok(result)
}
type ScopeRows = BTreeMap<String, (String, f64)>;
fn observe(db: &Connection, owner: &str) -> Result<ScopeRows, NativeReadReply> {
    validate_preference_schema(db).map_err(|_| unavailable())?;
    let mut stmt=db.prepare("SELECT key,value,updated_at FROM main.user_preferences WHERE user_id=?1 COLLATE BINARY AND key COLLATE BINARY IN ('capability:read','capability:subscribe','capability:download','capability:send','send_enabled','auto_read','automatic_ai_paused')").map_err(|_|unavailable())?;
    let rows = stmt
        .query_map([owner], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, f64>(2)?,
            ))
        })
        .map_err(|_| unavailable())?;
    let mut result = BTreeMap::new();
    for row in rows {
        let (key, value, stamp) = row.map_err(|_| unavailable())?;
        if !stamp.is_finite() || result.insert(key, (value, stamp)).is_some() {
            return Err(unavailable());
        }
    }
    Ok(result)
}
fn serve(
    pending: PendingPrimaryMcp<'_>,
    store: &ReadStore,
    writer: &mut Connection,
    policy: &SelectedAuthStartup,
) -> Result<NativeReadReply, NativeReadReply> {
    let path = pending.head().raw_target().to_owned();
    if pending.head().method() != "POST"
        || !matches!(
            path.as_str(),
            "/v1/preferences/capabilities"
                | "/v1/preferences/send"
                | "/v1/preferences/reading"
                | "/v1/preferences/ai"
        )
    {
        return Err(reply(404, "not found"));
    }
    let owned: Vec<_> = pending
        .head()
        .header_pairs()
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect();
    let headers: Vec<_> = owned
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let witness = policy
        .empty_inbound_registration_witness()
        .ok_or_else(unavailable)?;
    if !witness.proves_no_inbound_match_for(policy) {
        return Err(unavailable());
    }
    let origin = format!(
        "http://{}",
        headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("host"))
            .map(|(_, value)| *value)
            .unwrap_or("")
    );
    if headers.iter().any(|(key, value)| {
        (key.eq_ignore_ascii_case("origin") && !value.is_empty() && *value != origin)
            || key.eq_ignore_ascii_case("Forwarded")
            || key.eq_ignore_ascii_case("X-Forwarded-Proto")
    }) {
        return Err(reply(403, "forbidden"));
    }
    if !store
        .connection
        .is_readonly("main")
        .map_err(|_| unavailable())?
        || !writer.is_autocommit()
    {
        return Err(unavailable());
    }
    let started = clock()?;
    let expected = read_credential(store, policy, &headers, &path, started)?;
    if path == "/v1/preferences/ai" && !expected.is_personal() {
        return Err(reply(409, "personal login required"));
    }
    if read_credential(store, policy, &headers, &path, started)? != expected {
        return Err(unavailable());
    }
    let raw = pending.read_body().map_err(super::receive_refusal)?;
    let body: Value = serde_json::from_slice(raw.body()).map_err(|_| reply(400, "invalid JSON"))?;
    let updates = patch(&path, &body)?;
    let tx = writer
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| unavailable())?;
    let now = clock()?;
    same_writer_credential(&tx, policy, &headers, &path, now, &expected)?;
    let owner = expected.user();
    let mut retained = observe(&tx, owner)?;
    if observe(&store.connection, owner)? != retained {
        return Err(unavailable());
    }
    for (key, enabled) in &updates {
        let value = if *key == "auto_read" {
            if *enabled {
                "true"
            } else {
                "false"
            }
        } else if *enabled {
            "1"
        } else {
            "0"
        };
        let changed=if *key=="auto_read"{
            tx.execute(include_str!("owner_reading_preference_write.sql"),params![owner,value,now])
        }else if *key=="automatic_ai_paused" {
            tx.execute(include_str!("owner_ai_preference_write.sql"),params![owner,value,now])
        }else{
            tx.execute("INSERT OR REPLACE INTO main.user_preferences(user_id,key,value,updated_at) VALUES(?1,?2,?3,?4)",params![owner,key,value,now])
        }.map_err(|_|unavailable())?;
        if changed != 1 {
            return Err(unavailable());
        }
        retained.insert((*key).to_owned(), (value.to_owned(), now));
    }
    if observe(&tx, owner)? != retained {
        return Err(unavailable());
    }
    // User preferences intentionally do not require the *old* send/read gate;
    // otherwise users could never restore disabled permissions.
    same_writer_credential(&tx, policy, &headers, &path, clock()?, &expected)?;
    tx.commit().map_err(|_| unavailable())?;
    if observe(writer, owner)? != retained
        || observe(&store.connection, owner)? != retained
        || read_credential(store, policy, &headers, &path, clock()?)? != expected
    {
        return Err(unavailable());
    }
    if path == "/v1/preferences/ai" {
        let paused = retained
            .get("automatic_ai_paused")
            .ok_or_else(unavailable)?
            .0
            == "1";
        return Ok(NativeReadReply {
            status: 200,
            body: json!({"paused":paused}),
        });
    }
    if path == "/v1/preferences/reading" {
        let enabled = retained.get("auto_read").ok_or_else(unavailable)?.0 == "true";
        return Ok(NativeReadReply {
            status: 200,
            body: json!({"auto_read":enabled}),
        });
    }
    let values =
        observed_direct_capabilities(&store.connection, owner).map_err(|_| unavailable())?;
    let body = if path == "/v1/preferences/send" {
        json!({"send_enabled":values.send()})
    } else {
        json!({"capabilities":{"read":values.read(),"subscribe":values.subscribe(),"download":values.download(),"send":values.send()}})
    };
    Ok(NativeReadReply { status: 200, body })
}
pub(super) fn serve_preferences_write(
    pending: PendingPrimaryMcp<'_>,
    store: &ReadStore,
    writer: &mut Connection,
    policy: &SelectedAuthStartup,
) -> NativeReadReply {
    serve(pending, store, writer, policy).unwrap_or_else(|r| r)
}

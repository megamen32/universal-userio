//! Read-only connector preflight for the existing public button-click tool.
//! The parent HTTP dispatcher admits the configured bearer first. No callback
//! submission or journal claim occurs here; the action route revalidates.
use super::{reply_ready, VerifiedOwner};
use crate::store::Config;
use base64::Engine;
use serde_json::{json, Value};

pub(super) fn owner_ready(config: &Config, owner: &VerifiedOwner) -> Result<(), &'static str> {
    if !matches!(owner, VerifiedOwner::Client(_))
        && std::env::var("USERIO_TEST_DRAFT").ok().as_deref() != Some("1")
    {
        return Err("unsupported_operation");
    }
    if matches!(owner, VerifiedOwner::Client(_)) && !reply_ready(config) {
        return Err("forbidden");
    }
    Ok(())
}

pub(super) fn prepare(
    config: &Config,
    request: &Value,
    owner: Option<(&VerifiedOwner, &tokio::runtime::Runtime)>,
) -> Value {
    match prepare_inner(config, request, owner) {
        Ok(value) => value,
        Err(code) => json!({"ok":false,"error":{"code":code,"effect":"none"}}),
    }
}

fn prepare_inner(
    config: &Config,
    request: &Value,
    owner: Option<(&VerifiedOwner, &tokio::runtime::Runtime)>,
) -> Result<Value, &'static str> {
    let (owner, runtime) = owner.ok_or("unsupported_operation")?;
    owner_ready(config, owner)?;
    let fields = request.as_object().ok_or("invalid_request")?;
    if fields.len() != 6
        || ![
            "account_id",
            "peer_id",
            "message_id",
            "row",
            "column",
            "button_text",
        ]
        .iter()
        .all(|key| fields.contains_key(*key))
        || request["account_id"] != config.account
    {
        return Err("forbidden");
    }
    let peer = request["peer_id"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256)
        .ok_or("invalid_request")?;
    let message_id = request["message_id"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 10 && s.bytes().all(|b| b.is_ascii_digit()))
        .filter(|s| s.parse::<i32>().is_ok_and(|id| id > 0))
        .ok_or("invalid_request")?;
    let row = request["row"]
        .as_u64()
        .filter(|v| *v <= 99)
        .ok_or("invalid_request")? as u32;
    let column = request["column"]
        .as_u64()
        .filter(|v| *v <= 99)
        .ok_or("invalid_request")? as u32;
    let text = request["button_text"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.chars().count() <= 256)
        .ok_or("invalid_request")?;
    // Accept only the same canonical and legacy stored identifiers that the
    // action route accepts. Two matching rows are ambiguous, not a fallback.
    let scoped = format!("{}|{peer}:{message_id}", config.account);
    let legacy = format!("{peer}:{message_id}");
    let canonical = config.scoped_message(&scoped).map_err(|_| "unavailable")?;
    let legacy_reference = config.scoped_message(&legacy).map_err(|_| "unavailable")?;
    let reference = match (canonical, legacy_reference) {
        (Some(reference), None) | (None, Some(reference)) => reference,
        _ => return Err("forbidden"),
    };
    if reference.peer_id != peer {
        return Err("forbidden");
    }
    let db = std::path::Path::new(&config.db);
    let data = match owner {
        VerifiedOwner::Client(client) => runtime.block_on(client.button_prepare_stored(
            db,
            &config.user,
            &config.account,
            &reference.message_id,
            row,
            column,
            text,
        )),
        VerifiedOwner::Synthetic(client) => runtime.block_on(client.button_prepare_stored(
            db,
            &config.user,
            &config.account,
            &reference.message_id,
            row,
            column,
            text,
        )),
    }
    .map_err(|_| "forbidden")?;
    Ok(
        json!({"ok":true,"account_id":config.account,"peer_id":peer,"message_id":message_id,
        "button_text":text,"callback_data_base64":base64::engine::general_purpose::STANDARD.encode(data)}),
    )
}

//! Exact literal recipient draft preparation. Recipient and canonical chat
//! metadata are re-observed within the admitted transaction, never inferred
//! from an externally supplied identity or a provider response.
use super::{
    apply_admitted_prepare, parse_known_text_prepare, python_space, KnownTextPrepare,
    LiteralTextPrepare, PrepareTextError, TextPrepareRequest,
};
use crate::{conversation_identity::lookup_conversation_identity, AdmittedOwner};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub(crate) fn parse_text_prepare(args: &Value) -> Result<TextPrepareRequest<'_>, PrepareTextError> {
    let fields = args.as_object().ok_or(PrepareTextError::InvalidRequest)?;
    if !fields.contains_key("identifier") {
        return parse_known_text_prepare(args).map(TextPrepareRequest::Known);
    }
    if fields
        .keys()
        .any(|k| matches!(k.as_str(), "media" | "reply_to" | "entities"))
    {
        return Err(PrepareTextError::Unsupported);
    }
    if fields.keys().any(|k| {
        !matches!(
            k.as_str(),
            "conversation_id" | "account_ref" | "identifier" | "text" | "request_id"
        )
    }) || fields
        .get("conversation_id")
        .is_some_and(|v| v.as_str().is_none_or(|s| !s.is_empty()))
    {
        return Err(PrepareTextError::InvalidRequest);
    }
    let text = fields
        .get("text")
        .and_then(Value::as_str)
        .filter(|s| s.chars().count() <= 65_536)
        .map(|s| s.trim_matches(python_space))
        .filter(|s| !s.is_empty())
        .ok_or(PrepareTextError::InvalidRequest)?;
    let account_ref = fields
        .get("account_ref")
        .and_then(Value::as_str)
        .filter(|s| s.chars().count() <= 128)
        .map(|s| s.trim_matches(python_space))
        .filter(|s| !s.is_empty())
        .ok_or(PrepareTextError::InvalidRequest)?;
    let identifier = fields
        .get("identifier")
        .and_then(Value::as_str)
        .filter(|s| s.chars().count() <= 256)
        .map(|s| s.trim_matches(python_space))
        .filter(|s| !s.is_empty())
        .ok_or(PrepareTextError::InvalidRequest)?;
    let request_id = fields
        .get("request_id")
        .and_then(Value::as_str)
        .filter(|s| {
            (16..=80).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        })
        .ok_or(PrepareTextError::InvalidRequest)?;
    Ok(TextPrepareRequest::Literal(LiteralTextPrepare {
        account_ref,
        identifier,
        text,
        request_id,
    }))
}

#[derive(PartialEq, Eq)]
struct LiteralBinding {
    source: String,
    account_ref: String,
    peer_id: String,
    route: String,
    key: String,
    peer: Value,
}

fn observe_literal_binding(
    tx: &Connection,
    owner: &AdmittedOwner<'_>,
    request: &LiteralTextPrepare<'_>,
) -> Result<LiteralBinding, PrepareTextError> {
    let row: Option<(String, i64, i64, bool)> = tx
        .query_row(
            "SELECT provider,enabled,can_reply,credential_ref='sms-native:default' COLLATE BINARY
         FROM main.provider_accounts WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY",
            params![owner.user_id(), request.account_ref],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((provider, enabled, reply, native_sms)) = row else {
        return Err(PrepareTextError::AccountUnavailable);
    };
    if enabled == 0 || reply == 0 {
        return Err(PrepareTextError::AccountUnavailable);
    }
    let provider = provider.trim_matches(python_space).to_ascii_lowercase();
    if !matches!(provider.as_str(), "sms" | "whatsapp") {
        return Err(PrepareTextError::Unsupported);
    }
    let peer = userio_core::contact_projection::project_literal_contact(
        &provider,
        request.account_ref,
        request.identifier,
    )
    .map_err(|_| PrepareTextError::InvalidRequest)?;
    let source = peer["channel"]
        .as_str()
        .ok_or(PrepareTextError::Changed)?
        .to_owned();
    let peer_id = peer["peer_id"]
        .as_str()
        .ok_or(PrepareTextError::Changed)?
        .to_owned();
    let route = peer["route_id"]
        .as_str()
        .ok_or(PrepareTextError::Changed)?
        .to_owned();
    let key =
        userio_core::peer_identity::conversation_key(userio_core::peer_identity::PeerLexemes {
            source: &source,
            account_ref: request.account_ref,
            peer_id: &peer_id,
            sender: &peer_id,
            sender_folded: &peer_id,
            telegram_numeric_peer: false,
            native_sms,
        });
    Ok(LiteralBinding {
        source,
        account_ref: request.account_ref.to_owned(),
        peer_id,
        route,
        key,
        peer,
    })
}

#[derive(Debug, PartialEq, Eq)]
struct ExistingLiteralChat {
    id: String,
    source: String,
    account_ref: String,
    peer_id: String,
    kind: String,
    route: String,
}
fn literal_chat_by_key(
    tx: &Connection,
    owner: &AdmittedOwner<'_>,
    key: &str,
) -> Result<Option<ExistingLiteralChat>, PrepareTextError> {
    Ok(tx.query_row(
        "SELECT id,source,account_ref,peer_id,conversation_kind,route_id FROM main.conversations
         WHERE user_id=?1 COLLATE BINARY AND conversation_key=?2 COLLATE BINARY",
        params![owner.user_id(),key],|r|Ok(ExistingLiteralChat{id:r.get(0)?,source:r.get(1)?,account_ref:r.get(2)?,peer_id:r.get(3)?,kind:r.get(4)?,route:r.get(5)?}),
    ).optional()?)
}
fn exact_literal_chat(
    tx: &Connection,
    owner: &AdmittedOwner<'_>,
    binding: &LiteralBinding,
    id: &str,
) -> Result<(), PrepareTextError> {
    let expected = ExistingLiteralChat {
        id: id.into(),
        source: binding.source.clone(),
        account_ref: binding.account_ref.clone(),
        peer_id: binding.peer_id.clone(),
        kind: "direct".into(),
        route: binding.route.clone(),
    };
    if literal_chat_by_key(tx, owner, &binding.key)?.as_ref() != Some(&expected) {
        return Err(PrepareTextError::BindingChanged);
    }
    let canonical =
        lookup_conversation_identity(tx, owner, id)?.ok_or(PrepareTextError::BindingChanged)?;
    if canonical.id != id
        || canonical.source != binding.source
        || canonical.account_ref != binding.account_ref
        || canonical.peer_id != binding.peer_id
    {
        return Err(PrepareTextError::BindingChanged);
    }
    Ok(())
}
fn ensure_literal_chat(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    binding: &LiteralBinding,
    now: f64,
) -> Result<String, PrepareTextError> {
    if !now.is_finite() {
        return Err(PrepareTextError::InvalidRequest);
    }
    let id = if let Some(row) = literal_chat_by_key(tx, owner, &binding.key)? {
        // Preserve the actual known canonical chat. Legacy fills empty
        // metadata; do not silently remap a conflicting selected account,
        // peer, route or non-direct conversation.
        if row.source != binding.source
            || (!row.account_ref.is_empty() && row.account_ref != binding.account_ref)
            || (!row.peer_id.is_empty() && row.peer_id != binding.peer_id)
            || (!row.route.is_empty() && row.route != binding.route)
            || !matches!(row.kind.as_str(), "" | "unknown" | "direct")
        {
            return Err(PrepareTextError::BindingChanged);
        }
        if row.account_ref.is_empty()
            || row.peer_id.is_empty()
            || row.route.is_empty()
            || row.kind != "direct"
        {
            if tx.execute("UPDATE main.conversations SET account_ref=?1,peer_id=?2,conversation_kind='direct',
                route_id=CASE WHEN route_id='' THEN ?3 ELSE route_id END
                WHERE user_id=?4 COLLATE BINARY AND id=?5 COLLATE BINARY AND conversation_key=?6 COLLATE BINARY
                AND source=?7 COLLATE BINARY AND account_ref=?8 COLLATE BINARY AND peer_id=?9 COLLATE BINARY
                AND conversation_kind=?10 COLLATE BINARY AND route_id=?11 COLLATE BINARY",
                params![binding.account_ref,binding.peer_id,binding.route,owner.user_id(),row.id,binding.key,row.source,row.account_ref,row.peer_id,row.kind,row.route])?!=1 {
                return Err(PrepareTextError::BindingChanged);
            }
        }
        row.id
    } else {
        let digest = format!(
            "{:x}",
            Sha256::digest(format!("{}\0{}", owner.user_id(), binding.key).as_bytes())
        );
        let id = format!("conv_{}", &digest[..24]);
        if tx.execute("INSERT INTO main.conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at,account_ref,peer_id,conversation_kind)
            VALUES(?1,?2,?3,?4,?5,?6,NULL,'approve',?7,?8,?6,'direct')",
            params![owner.user_id(),id,binding.key,binding.route,binding.source,binding.peer_id,now,binding.account_ref])?!=1 {
            return Err(PrepareTextError::Changed);
        }
        id
    };
    exact_literal_chat(tx, owner, binding, &id)?;
    Ok(id)
}

pub(super) fn apply_admitted_text_prepare(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    request: &TextPrepareRequest<'_>,
    now: f64,
) -> Result<Value, PrepareTextError> {
    match request {
        TextPrepareRequest::Known(known) => apply_admitted_prepare(tx, owner, known, now),
        TextPrepareRequest::Literal(literal) => {
            let binding = observe_literal_binding(tx, owner, literal)?;
            let id = ensure_literal_chat(tx, owner, &binding, now)?;
            let known = KnownTextPrepare {
                conversation_id: &id,
                account_ref: Some(literal.account_ref),
                text: literal.text,
                request_id: literal.request_id,
            };
            let mut response = apply_admitted_prepare(tx, owner, &known, now)?;
            if observe_literal_binding(tx, owner, literal)? != binding {
                return Err(PrepareTextError::BindingChanged);
            }
            exact_literal_chat(tx, owner, &binding, &id)?;
            if response["conversation_id"].as_str() != Some(id.as_str())
                || response["peer"] != Value::Null
            {
                return Err(PrepareTextError::Changed);
            }
            response["peer"] = binding.peer;
            Ok(response)
        }
    }
}

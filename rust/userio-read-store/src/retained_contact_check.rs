//! Metadata-only contact proof over existing retained SMS/WhatsApp history.
//! No provider refresh, identity resolution, drafts, content return or grant.
use serde_json::{json, Value};
use std::collections::BTreeSet;

#[derive(Clone, Copy)]
pub(super) struct ContactCheckScope<'a> {
    pub(super) owner: &'a str,
    pub(super) account: &'a str,
    pub(super) channel: &'a str,
    pub(super) conversation: &'a str,
    pub(super) peer: &'a str,
    pub(super) kind: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ContactPageError {
    Invalid(&'static str),
    Denied(&'static str),
    Unavailable,
}

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(v)) => *v,
        Some(Value::Number(v)) => v.as_f64() != Some(0.0),
        Some(Value::String(v)) => !v.is_empty(),
        Some(Value::Array(v)) => !v.is_empty(),
        Some(Value::Object(v)) => !v.is_empty(),
    }
}

fn proof_status(message: &Value, key: &str) -> bool {
    match message.get(key) {
        None | Some(Value::Null) => true,
        Some(value) => matches!(
            value.as_str(),
            Some("sent" | "delivered" | "read" | "complete")
        ),
    }
}

/// Mirrors the retained-only branch of legacy contact_check.has_contacted.
/// The supplied page reader is the existing same-owner stored history effect.
/// Exhaustion of retained data cannot certify provider-wide non-contact.
pub(super) fn retained_contact_check(
    scope: ContactCheckScope<'_>,
    limit: usize,
    max_pages: usize,
    checked_at: f64,
    mut page: impl FnMut(&str, usize) -> Result<Value, ContactPageError>,
) -> Result<Value, ContactPageError> {
    use ContactPageError::*;
    if !(1..=100).contains(&limit) {
        return Err(Invalid("limit_must_be_1_to_100"));
    }
    if !(1..=10).contains(&max_pages) {
        return Err(Invalid("max_pages_must_be_1_to_10"));
    }
    if !checked_at.is_finite()
        || scope.owner.is_empty()
        || scope.account.is_empty()
        || scope.conversation.is_empty()
        || !matches!(scope.channel, "sms" | "whatsapp")
    {
        return Err(Unavailable);
    }
    let mut result = json!({
        "schema":"userio.contact-check.v1","status":"UNKNOWN","reason":"partial_history",
        "scope":{
            "principal_user_id":scope.owner,"account_ref":scope.account,
            "channel":scope.channel,"conversation_id":scope.conversation,"peer_id":scope.peer,
            "identity":"exact_existing_conversation","history":"retained_history",
            "other_accounts_channels_checked":false,"team_history_checked":false,
            "deleted_inaccessible_history_checked":false
        },
        "evidence":[],"coverage":{"pages_checked":0,"messages_checked":0,"partial":true,
                                  "exhausted":false,"next_cursor":""},
        "fresh":false,"observed_at":null,"checked_at":checked_at,
        "provider_read_acknowledged":false
    });
    if scope.kind != "direct" || scope.peer.is_empty() {
        result["reason"] = json!("identity_not_exact_direct_contact");
        return Ok(result);
    }
    let mut cursor = String::new();
    let mut seen = BTreeSet::new();
    let mut messages_checked = 0usize;
    for pages_checked in 1..=max_pages {
        let response = match page(&cursor, limit) {
            Ok(response) => response,
            Err(Denied(reason)) => return Err(Denied(reason)),
            Err(_) => {
                result["reason"] = json!("history_unavailable");
                return Ok(result);
            }
        };
        result["coverage"]["pages_checked"] = json!(pages_checked);
        // Existing stored history has no provider freshness/observation proof.
        // Never reinterpret a provider page as retained-only evidence.
        let messages = response["messages"].as_array();
        let next = response["next_cursor"].as_str();
        if response["account_ref"].as_str() != Some(scope.account)
            || response["conversation_id"].as_str() != Some(scope.conversation)
            || response["mode"].as_str() != Some("stored")
            || response["fresh"] != false
            || response["partial"] != true
            || response
                .get("provider_read_acknowledged")
                .is_some_and(|v| v != false)
            || messages.is_none()
            || next.is_none()
        {
            result["reason"] = json!("history_scope_or_receipt_invalid");
            return Ok(result);
        }
        let Some(messages) = messages else {
            return Err(Unavailable);
        };
        let Some(next) = next else {
            return Err(Unavailable);
        };
        if messages.len() > limit || next.chars().count() > 1024 {
            result["reason"] = json!("history_scope_or_receipt_invalid");
            return Ok(result);
        }
        result["coverage"]["next_cursor"] = json!(next);
        for message in messages {
            messages_checked += 1;
            result["coverage"]["messages_checked"] = json!(messages_checked);
            let source = &message["source"];
            if !source.is_object()
                || source["account_ref"].as_str() != Some(scope.account)
                || source["conversation_id"].as_str() != Some(scope.conversation)
                || source["peer_id"].as_str() != Some(scope.peer)
                || source["channel"].as_str() != Some(scope.channel)
            {
                result["reason"] = json!("message_scope_invalid");
                return Ok(result);
            }
            match source["direction"].as_str() {
                Some("incoming") => continue,
                Some("outgoing") => (),
                _ => {
                    result["reason"] = json!("message_direction_unknown");
                    return Ok(result);
                }
            }
            if !proof_status(message, "status")
                || !proof_status(message, "delivery_status")
                || truthy(message.get("draft"))
                || truthy(message.get("is_draft"))
            {
                continue;
            }
            let mid = source["message_id"].as_str().filter(|v| !v.is_empty());
            let provider_mid = source["provider_message_id"]
                .as_str()
                .filter(|v| !v.is_empty());
            let at = message["at"].as_f64().filter(|v| v.is_finite() && *v > 0.0);
            let (Some(mid), Some(provider_mid), Some(_at)) = (mid, provider_mid, at) else {
                continue;
            };
            result["status"] = json!("CONTACTED");
            result["reason"] = json!("historical_outgoing_message");
            result["evidence"] = json!([{
                "account_ref":scope.account,"channel":scope.channel,"conversation_id":scope.conversation,
                "message_id":mid,"provider_message_id":provider_mid,"at":message["at"],
                "direction":"outgoing","kind":"normalized_history_message"
            }]);
            return Ok(result);
        }
        if next.is_empty() {
            return Ok(result);
        }
        if !seen.insert(next.to_owned()) {
            result["reason"] = json!("pagination_cycle");
            return Ok(result);
        }
        cursor = next.to_owned();
    }
    result["reason"] = json!("page_budget_exhausted");
    Ok(result)
}

#[cfg(test)]
#[path = "retained_contact_check_tests.rs"]
mod tests;

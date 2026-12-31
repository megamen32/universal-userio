//! Exact bounded fictional response source shape of legacy HttpConnector
//! capabilities and ConnectorRegistry.execute(history_page). No client,
//! provider request, registry selection, scope proof, admission, ACK, retained
//! response body or positive receipt. The future actual request producer must
//! independently establish owner/account/conversation/capability custody.
use super::{structural_refusal, Refusal, Target};
use crate::{connector_capabilities::declared_capabilities, read_contract::normalize_read_error};
use serde_json::Value;

// Ordinary legacy _request reads max 2,000,000 bytes for capabilities and
// history_page. This decoder never creates the socket or reads from it.
const MAX_RESPONSE_BYTES: usize = 2_000_000;

fn decode(raw: &[u8]) -> Option<Value> {
    if raw.len() > MAX_RESPONSE_BYTES {
        return None;
    }
    let value: Value = serde_json::from_slice(raw).ok()?;
    // Legacy exact Python type(version) is int, not bool or 1.0.
    if !value.is_object() || value.get("version")?.as_i64() != Some(1) {
        return None;
    }
    Some(value)
}

/// Only an observed declaration, not capability approval or a connector
/// handle. No arbitrary provider strings or raw response exported.
pub(crate) struct CapabilityObservation {
    history_page: bool,
}

impl CapabilityObservation {
    pub(crate) fn advertises_history_page(&self) -> bool {
        self.history_page
    }
}

/// Legacy HttpConnector.capabilities strict V1 envelope and existing exact
/// declared-capability set normalization. Any malformed shape unavailable.
pub(crate) fn decode_capabilities(raw: &[u8]) -> Result<CapabilityObservation, ()> {
    let value = decode(raw).ok_or(())?;
    let declared = declared_capabilities(value.get("capabilities").ok_or(())?).ok_or(())?;
    Ok(CapabilityObservation {
        history_page: declared.contains("history_page"),
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HistoryResponse {
    EnvelopeRefusal {
        code: &'static str,
        effect: &'static str,
    },
    RowRefusal(Refusal),
    /// Matching envelope and first-row structural checks did not refuse.
    /// No receipt, data/body extraction, dispatch, scope, grant or ACK.
    EnvelopeAndRowShapeObserved,
}

const UNKNOWN: HistoryResponse = HistoryResponse::EnvelopeRefusal {
    code: "unknown",
    effect: "unknown",
};

/// Fixed history_page operation only. Its legacy Registry.execute success
/// requires effect "accepted", unlike channels.read/history/history.refresh.
/// Expected request_id is the retained future request reference; equality
/// alone is not any authorization. Never return the raw result/body.
pub(crate) fn observe_history_response(
    raw: &[u8],
    expected_request_id: &str,
    target: &Target<'_>,
) -> HistoryResponse {
    let Some(value) = decode(raw) else {
        return UNKNOWN;
    };
    if expected_request_id.is_empty()
        || value.get("request_id").and_then(Value::as_str) != Some(expected_request_id)
    {
        return UNKNOWN;
    }
    match value.get("ok").and_then(Value::as_bool) {
        Some(false) => {
            // Fixed history_page codes/effects have the exact same typed
            // mapping as the existing read normalizer. Never export details.
            let (code, effect) =
                normalize_read_error(&value["error"]["code"], &value["error"]["effect"]);
            HistoryResponse::EnvelopeRefusal { code, effect }
        }
        Some(true)
            if value["effect"].as_str() == Some("accepted") && value["result"].is_object() =>
        {
            match structural_refusal(target, &value["result"]) {
                Some(reason) => HistoryResponse::RowRefusal(reason),
                None => HistoryResponse::EnvelopeAndRowShapeObserved,
            }
        }
        _ => UNKNOWN,
    }
}

#[path = "telegram_registry_response_reader.rs"]
pub(crate) mod reader;

#[cfg(test)]
#[path = "telegram_registry_response_tests.rs"]
mod tests;

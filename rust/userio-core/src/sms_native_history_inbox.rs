//! Exact ordinary native SMS captured message → legacy universal inbox
//! decoder. No owner, route authorization, ACK or message sink is issued.
//! Content is retained privately in the same captured history page only.
use super::{HistoryDirection, HistoryError};
use crate::{
    inbox_envelope,
    inbox_envelope_metadata::{python_trim, raw_scalar_text, Metadata},
};
use serde_json::{json, Value};

pub(super) struct CapturedSmsInbox {
    metadata: Metadata,
    body: String,
    outbox_receipt: String,
    account_label: &'static str,
    route_label: &'static str,
}

impl CapturedSmsInbox {
    pub(super) fn ordinary(&self,direction:HistoryDirection)->Result<super::SmsHistoryRow<'_>,HistoryError>{
        use crate::inbox_envelope_metadata::Direction;
        let (expected,raw)=match direction {HistoryDirection::Incoming=>(Direction::Incoming,"incoming"),HistoryDirection::Outgoing=>(Direction::Outgoing,"outgoing")};
        if self.metadata.direction!=expected
            || self.metadata.source!="sms" || self.account_label!="sms" || self.route_label!="sms"
            || self.metadata.sender.is_empty() || (raw=="incoming" && !self.outbox_receipt.is_empty())
            || self.outbox_receipt.chars().any(char::is_control) || !self.metadata.received_at.is_finite() {
            return Err(HistoryError::MissingDeliveryObservation);
        }
        Ok(super::SmsHistoryRow{message_id:&self.metadata.message_id,sender:&self.metadata.sender,body:&self.body,
            received_at:self.metadata.received_at,provider_read:self.metadata.provider_read,reconciliation:self.metadata.reconciliation,
            direction:raw,outbox_receipt:&self.outbox_receipt})
    }
}

/// Legacy sms_address normalizes ordinary Russian ASCII formatting and
/// preserves sender names/short codes. Unproved non-ASCII numeric-only
/// forms refuse rather than guess Python str.isdigit normalization.
pub(crate) fn sms_address(value: &str) -> Result<String, HistoryError> {
    let value = python_trim(value);
    if value.is_empty() {
        return Err(HistoryError::InvalidPage);
    }
    let punctuation = |c| matches!(c, '+' | ' ' | '(' | ')' | '-');
    if value.chars().all(|c| c.is_ascii_digit() || punctuation(c)) {
        let digits: String = value.chars().filter(char::is_ascii_digit).collect();
        if digits.len() == 11 && matches!(digits.as_bytes()[0], b'7' | b'8') {
            return Ok(format!("+7{}", &digits[1..]));
        }
    } else if value.chars().all(|c| c.is_numeric() || punctuation(c))
        && value.chars().any(|c| !c.is_ascii() && c.is_numeric())
    {
        return Err(HistoryError::InvalidPage);
    }
    Ok(value.to_owned())
}

pub(super) fn captured_item(
    row: &Value,
    id: &str,
    direction: HistoryDirection,
    received_at: f64,
    reconciliation: bool,
) -> Result<CapturedSmsInbox, HistoryError> {
    if python_trim(id) != id {
        return Err(HistoryError::InvalidPage);
    }
    let sender = sms_address(
        row.get("contact_number")
            .and_then(Value::as_str)
            .ok_or(HistoryError::InvalidPage)?,
    )?;
    let body = row
        .get("body")
        .and_then(Value::as_str)
        .ok_or(HistoryError::InvalidPage)?;
    let direction = match direction {
        HistoryDirection::Incoming => "incoming",
        HistoryDirection::Outgoing => "outgoing",
    };
    let receipt =
        raw_scalar_text(row.get("receipt_id"), "").map_err(|_| HistoryError::InvalidPage)?;
    // Legacy UserIOIngressClient.send_message includes these exact fields,
    // with provider_read and receipt only when present. No peer/account/
    // route/attachments claims enter the pure message decoder.
    let mut payload = json!({
        "schema":"universal.inbox.message.v1","source":"sms","message_id":id,
        "sender":sender,"body":body,"received_at":received_at,"direction":direction,
        "reconciliation":reconciliation
    });
    if let Some(read) = row.get("provider_read").filter(|value| !value.is_null()) {
        payload["provider_read"] = read.clone();
    }
    if !receipt.is_empty() {
        payload["outbox_receipt"] = json!(receipt);
    }
    // Timestamp already supplied; zero fallback never used. The existing
    // decoder preserves SMS body whitespace and caps the existing receipt.
    let decoded = inbox_envelope::decode(&payload, 0.0).map_err(|_| HistoryError::InvalidPage)?;
    if !decoded.attachments.is_empty() || decoded.peer_profile.is_some() {
        return Err(HistoryError::InvalidPage);
    }
    Ok(CapturedSmsInbox {
        metadata: decoded.metadata,
        body: decoded.body,
        outbox_receipt: decoded.outbox_receipt,
        account_label: "sms",
        route_label: "sms",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_fictional_capture_preserves_sms_fields_without_grant() {
        let decoded=captured_item(&json!({"contact_number":" 8 (900) 000-00-00 ","body":"  fictional  ","provider_read":false,"receipt_id":"fixture"}),
            "sms-native:21",HistoryDirection::Outgoing,1.,true).ok().unwrap();
        assert_eq!(decoded.metadata.sender, "+79000000000");
        assert_eq!(decoded.metadata.provider_read, Some(false));
        assert_eq!(
            decoded.metadata.direction,
            crate::inbox_envelope_metadata::Direction::Outgoing
        );
        assert!(decoded.metadata.reconciliation);
        assert_eq!(decoded.body, "  fictional  ");
        assert_eq!(decoded.outbox_receipt, "fixture");
        assert_eq!((decoded.account_label, decoded.route_label), ("sms", "sms"));
        assert!(captured_item(
            &json!({"contact_number":"fixture","body":"","provider_read":1}),
            "sms-native:21",
            HistoryDirection::Incoming,
            1.,
            false
        )
        .is_err());
    }
}

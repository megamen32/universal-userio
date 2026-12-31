//! Provider wire projection of an existing Yandex Xiva text delivery readback.
//! No socket, credential, send or claim is created here. A positive comparison
//! is evidence for an independently scoped caller, not an authority receipt.
use super::delivery_readback_match::{DeliveryWitness, ReadbackPlan};
use serde_json::{json, Value};

pub use super::delivery_readback_match::ExpectedMessage as DeliveryExpectation;

/// A negative observation says nothing about whether the original send
/// happened. It must never be treated as permission to submit it again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeliveryObservationError {
    InvalidExpectation,
    UnconfirmedAck,
    MissingWitness,
    MalformedHistory,
}

pub struct DeliveryReadback<'a> {
    expected: DeliveryExpectation<'a>,
    plan: ReadbackPlan,
}

/// Use the provider's acknowledged timestamp, never a timestamp supplied by
/// the caller or guessed from message history. Reject malformed scalar types.
pub fn plan_delivery_readback<'a>(
    ack: &Value,
    expected: DeliveryExpectation<'a>,
) -> Result<DeliveryReadback<'a>, DeliveryObservationError> {
    if expected.chat_id.is_empty()
        || expected.own_guid.is_empty()
        || expected.payload_id.is_empty()
        || expected.text.trim().is_empty()
    {
        return Err(DeliveryObservationError::InvalidExpectation);
    }
    let plan = ReadbackPlan::new(
        ack["Status"].as_u64(),
        ack["MessageInfo"]["TimestampMcs"].as_u64(),
    )
    .ok_or(DeliveryObservationError::UnconfirmedAck)?;
    Ok(DeliveryReadback { expected, plan })
}

impl DeliveryReadback<'_> {
    /// The caller still owns a fresh RequestId and the admitted history I/O.
    pub fn history_request(&self) -> Value {
        json!({
            "ChatId": self.expected.chat_id,
            "MaxTimestamp": self.plan.before(),
            "Limit": 1,
            "ChatDataFilter": {}
        })
    }

    /// The same five exact coordinates required by legacy client.history.
    /// No match is an unconfirmed readback, not a reason to resend.
    pub fn verify(&self, page: &Value) -> Result<Value, DeliveryObservationError> {
        let chats = match page.get("Chats") {
            Some(chats) => chats
                .as_array()
                .ok_or(DeliveryObservationError::MalformedHistory)?,
            None => return Err(DeliveryObservationError::MissingWitness),
        };
        for chat in chats {
            let chat_id = chat["ChatId"].as_str();
            if chat_id != Some(self.expected.chat_id) {
                continue;
            }
            let messages = match chat.get("Messages") {
                Some(messages) => messages
                    .as_array()
                    .ok_or(DeliveryObservationError::MalformedHistory)?,
                None => continue,
            };
            for entry in messages {
                let info = &entry["ServerMessage"]["ServerMessageInfo"];
                let plain = &entry["ServerMessage"]["ClientMessage"]["Plain"];
                let witness = DeliveryWitness {
                    chat_id,
                    sender: info["From"]["Guid"].as_str(),
                    payload_id: plain["PayloadId"].as_str(),
                    timestamp: info["Timestamp"].as_u64(),
                    text: plain["Text"]["MessageText"].as_str(),
                };
                if self.plan.matches(&self.expected, &witness) {
                    return Ok(json!({"receipt":self.plan.timestamp().to_string(),"chat":chat}));
                }
            }
        }
        Err(DeliveryObservationError::MissingWitness)
    }
}

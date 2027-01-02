//! Private, read-only inbound webhook payload projection from the existing
//! selected owner-wide event page. No endpoint, credential, delivery authority,
//! external request, cursor advancement, or settings mutation.
use super::*;
use sha2::{Digest, Sha256};

#[derive(Serialize)]
struct Payload<'a> {
    schema: &'static str,
    event_id: String,
    event: Event<'a>,
}

#[derive(Serialize)]
struct Event<'a> {
    seq: i64,
    source: &'a str,
    account_ref: &'a str,
    message_id: &'a str,
    conversation_id: &'a str,
    sender: &'a str,
    received_at: f64,
    sender_is_bot: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text_truncated: Option<bool>,
}

fn project(
    owner: &str,
    event: &WorkspaceEvent,
    include_text: bool,
) -> Result<Vec<u8>, WorkspaceEventsError> {
    let (text, text_truncated) = if include_text {
        let mut chars = event.body.chars();
        (
            Some(chars.by_ref().take(8000).collect()),
            Some(chars.next().is_some()),
        )
    } else {
        (None, None)
    };
    let mut digest = Sha256::new();
    digest.update(owner.as_bytes());
    digest.update([0]);
    digest.update(event.seq.to_string().as_bytes());
    let event_id = format!("{:x}", digest.finalize());
    serde_json::to_vec(&Payload {
        schema: "userio.inbound-message.v1",
        event_id,
        event: Event {
            seq: event.seq,
            source: &event.source,
            account_ref: &event.account_ref,
            message_id: &event.message_id,
            conversation_id: &event.conversation_id,
            sender: &event.sender,
            received_at: event.received_at,
            sender_is_bot: event.sender_is_bot,
            text,
            text_truncated,
        },
    })
    .map_err(|_| WorkspaceEventsError::InvalidStoredFacts)
}

impl ReadStore {
    /// This is a private projection, not permission to deliver. Derive the
    /// opt-in from the same owner's row in the same event read snapshot.
    pub(crate) fn prepare_webhook_event_projection(
        &self,
        fact: &AdmittedWorkspaceEvents<'_>,
    ) -> Result<Option<Vec<u8>>, WorkspaceEventsError> {
        if !std::ptr::eq(self, fact.store) {
            return Err(WorkspaceEventsError::AdmissionUnavailable);
        }
        match fact.read {
            ReadCapabilityFact::Enabled => (),
            ReadCapabilityFact::Disabled => {
                return Err(WorkspaceEventsError::ReadCapabilityDisabled)
            }
            ReadCapabilityFact::Unverified => {
                return Err(WorkspaceEventsError::AdmissionUnavailable)
            }
        }
        if fact.after < 0 || fact.limit != 1 {
            return Err(WorkspaceEventsError::InvalidCursorOrLimit);
        }
        let tx = self.connection.unchecked_transaction()?;
        let projection = (|| {
            let include_text = {
                let mut stmt = tx.prepare(
                    "SELECT enabled,include_message_text FROM main.user_webhook_settings WHERE user_id=?1 COLLATE BINARY LIMIT 2",
                )?;
                let mut rows = stmt.query([fact.owner.user_id()])?;
                let Some(row) = rows.next()? else {
                    return Ok(None);
                };
                let enabled: i64 = row.get(0)?;
                let include_text: i64 = row.get(1)?;
                if rows.next()?.is_some() {
                    return Err(WorkspaceEventsError::InvalidStoredFacts);
                }
                if enabled == 0 {
                    return Ok(None);
                }
                include_text != 0
            };
            let page =
                Self::workspace_events_in_snapshot(fact.owner, fact.read, fact.after, 1, &tx)?;
            page.events
                .first()
                .map(|event| project(fact.owner.user_id(), event, include_text))
                .transpose()
        })();
        tx.rollback()?;
        projection
    }
}

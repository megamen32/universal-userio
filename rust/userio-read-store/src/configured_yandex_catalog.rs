//! Actual ordinary selected Yandex catalog text projection and per-chat
//! first backfill position. No global ready/last-poll or historical fetch.
use super::super::{
    configured_connected_poll_source::{
        ConnectedSlotRunFailure, ConnectedSlotRunFailureReason as Failure, ConnectedSlotRunReceipt,
    },
    configured_inbound_write::{
        page::{stage_complete_text_page, CompleteTextIngressRow, SelectedPageCursor},
        yandex_identity, InboundMessageRow, InboundWriteError, SelectedIngressAccount,
    },
    VerifiedConfiguredOwner,
};
use super::{AccountRow, Error, ObservedYandexCatalog, RetainedYandex, SelectedYandexSlot};
use crate::ReadStore;
use rusqlite::{params, Connection, TransactionBehavior};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeSet;

const MAX_TIMESTAMP: u64 = 9_007_199_254_740_991;

fn preference(db: &Connection, owner: &str, key: &str) -> Result<Option<String>, Error> {
    let mut statement=db.prepare("SELECT value FROM main.user_preferences WHERE user_id=?1 COLLATE BINARY AND key=?2 COLLATE BINARY LIMIT 2").map_err(|_|Error::SourceUnavailable)?;
    let mut rows = statement
        .query(params![owner, key])
        .map_err(|_| Error::SourceUnavailable)?;
    let Some(row) = rows.next().map_err(|_| Error::SourceUnavailable)? else {
        return Ok(None);
    };
    let value = row.get(0).map_err(|_| Error::Scope)?;
    if rows.next().map_err(|_| Error::SourceUnavailable)?.is_some() {
        return Err(Error::Changed);
    }
    Ok(Some(value))
}
pub(super) fn sync_ready(db: &Connection, row: &AccountRow) -> Result<Option<String>, Error> {
    let value = preference(db, &row.user, &format!("yandex:sync-ready:{}", row.account))?;
    if value.as_deref().is_some_and(|v| !matches!(v, "" | "true")) {
        return Err(Error::Scope);
    }
    Ok(value)
}
fn scope_error(e: Error) -> Failure {
    match e {
        Error::Changed => Failure::CustodyChanged,
        Error::Scope => Failure::UnsupportedObservation,
        Error::SourceUnavailable => Failure::SourceUnavailable,
        Error::ObservationFailed => Failure::ObservationFailed,
    }
}
fn object<'a>(parent: &'a Value, key: &str, empty: &'a Value) -> Result<&'a Value, Error> {
    match parent.get(key) {
        None | Some(Value::Null) => Ok(empty),
        Some(v) if v.is_object() => Ok(v),
        _ => Err(Error::ObservationFailed),
    }
}
fn text<'a>(value: Option<&'a Value>) -> Result<Option<&'a str>, Error> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_str().map(Some).ok_or(Error::ObservationFailed),
    }
}
fn robot(value: Option<&Value>) -> Result<bool, Error> {
    match value {
        None | Some(Value::Null) | Some(Value::Bool(false)) => Ok(false),
        Some(Value::Bool(true)) => Ok(true),
        Some(v) if v.as_u64() == Some(0) => Ok(false),
        Some(v) if v.as_u64() == Some(1) => Ok(true),
        _ => Err(Error::ObservationFailed),
    }
}
#[derive(Deserialize)]
struct ProjectedRow {
    source: String,
    message_id: String,
    sender: String,
    sender_name: String,
    body: String,
    attachments: Vec<Value>,
    received_at: f64,
    edited_at: f64,
    direction: String,
    peer_id: String,
    conversation_title: String,
    conversation_kind: String,
    sender_is_bot: bool,
    reconciliation: bool,
}
struct CatalogChat {
    peer: String,
    timestamps: Vec<u64>,
    rows: Vec<ProjectedRow>,
}

/// Decode only canonical text and actual non-message control frames for
/// the existing pure Yandex projection. Known binary attachment fields
/// refuse the complete chat; never treat them as skipped control frames.
fn project_chat(
    account: &str,
    own_guid: &str,
    chat: &Value,
    first: bool,
) -> Result<CatalogChat, Error> {
    let peer = chat
        .get("ChatId")
        .and_then(Value::as_str)
        .filter(|v| yandex_identity(v))
        .ok_or(Error::Scope)?;
    let empty = json!({});
    let partner = object(chat, "PartnerInfo", &empty)?;
    let group = object(chat, "ChatInfo", &empty)?;
    let partner_display = text(partner.get("DisplayName"))?;
    let chat_name = text(group.get("Name"))?;
    let empty_rows = Vec::new();
    let raw = match chat.get("Messages") {
        None => &empty_rows,
        Some(v) => v.as_array().ok_or(Error::ObservationFailed)?,
    };
    let mut timestamps = Vec::new();
    let mut seen = BTreeSet::new();
    let mut decoded = Vec::new();
    for item in raw {
        if !item.is_object() {
            return Err(Error::ObservationFailed);
        }
        let server = object(item, "ServerMessage", &empty)?;
        let info = object(server, "ServerMessageInfo", &empty)?;
        let author = object(info, "From", &empty)?;
        let guid = text(author.get("Guid"))?.filter(|v| !v.is_empty());
        if guid.is_some_and(|v| !yandex_identity(v)) {
            return Err(Error::Scope);
        }
        let stamp = match info.get("Timestamp") {
            None | Some(Value::Null) => None,
            Some(v) if v.as_i64().is_some_and(|v| v <= 0) => None,
            Some(v) => Some(
                v.as_u64()
                    .filter(|v| *v <= MAX_TIMESTAMP)
                    .ok_or(Error::ObservationFailed)?,
            ),
        };
        if let Some(stamp) = stamp {
            if !seen.insert(stamp) {
                return Err(Error::Scope);
            }
            timestamps.push(stamp);
        }
        let client = object(server, "ClientMessage", &empty)?;
        let plain = object(client, "Plain", &empty)?;
        if ["Image", "MiscFile", "Voice"]
            .iter()
            .any(|key| plain.get(*key).is_some())
        {
            return Err(Error::ObservationFailed);
        }
        // Unknown non-text Plain fields cannot be promoted to a new message
        // class. Legacy ignores them if there is no text; retain no body.
        let (text_kind, body) = match plain.get("Text") {
            None | Some(Value::Null) => ("absent", None),
            Some(v) if v.is_object() => ("nested", text(v.get("MessageText"))?),
            Some(v) => ("direct", text(Some(v))?),
        };
        let has_body = body.is_some_and(|v| !v.is_empty());
        if has_body && (guid.is_none() || stamp.is_none()) {
            return Err(Error::ObservationFailed);
        }
        let last_edit = if has_body {
            match info.get("LastEditTimestamp") {
                None | Some(Value::Null) => None,
                Some(v) => Some(
                    v.as_f64()
                        .filter(|v| v.is_finite() && *v >= 0.)
                        .ok_or(Error::ObservationFailed)?,
                ),
            }
        } else {
            None
        };
        let author_display = text(author.get("DisplayName"))?;
        decoded.push(json!({"timestamp":stamp,"last_edit_timestamp":last_edit,"author_guid":guid,"author_display":author_display,
            "author_is_robot":robot(author.get("IsRobot"))?,"text_kind":text_kind,"body":body,
            "attachments":{"image":null,"misc_file":null,"voice":null}}));
    }
    let input = json!({"peer":peer,"partner_present":partner.as_object().is_some_and(|v|!v.is_empty()),
        "partner_display":partner_display,"chat_name":chat_name,"messages":decoded,
        "account_ref":account,"own_guid":own_guid,"reconciliation":first});
    let expected = decoded_text_count(&input)?;
    let result = userio_core::command::execute_pure(
        &json!({"version":1,"request_id":"selected-yandex-catalog","operation":"yandex.project_chat","input":input}),
    );
    if result.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(Error::ObservationFailed);
    }
    let rows: Vec<ProjectedRow> = serde_json::from_value(
        result
            .get("result")
            .and_then(|v| v.get("messages"))
            .ok_or(Error::ObservationFailed)?
            .clone(),
    )
    .map_err(|_| Error::ObservationFailed)?;
    if rows.len() != expected
        || rows.iter().any(|r| {
            r.source != "yandex"
                || r.peer_id != peer
                || !r.attachments.is_empty()
                || r.body.is_empty()
                || r.reconciliation != first
                || !r.received_at.is_finite()
                || !r.edited_at.is_finite()
        })
    {
        return Err(Error::ObservationFailed);
    }
    Ok(CatalogChat {
        peer: peer.to_owned(),
        timestamps,
        rows,
    })
}
fn decoded_text_count(input: &Value) -> Result<usize, Error> {
    Ok(input
        .get("messages")
        .and_then(Value::as_array)
        .ok_or(Error::ObservationFailed)?
        .iter()
        .filter(|m| {
            m.get("body")
                .and_then(Value::as_str)
                .is_some_and(|v| !v.is_empty())
        })
        .count())
}

impl RetainedYandex<'_, '_, '_> {
    fn verify_writer_account(&self, db: &Connection) -> Result<(), Error> {
        let mut statement=db.prepare("SELECT provider,credential_ref,enabled,can_read FROM main.provider_accounts WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY LIMIT 2").map_err(|_|Error::SourceUnavailable)?;
        let mut rows = statement
            .query(params![self.row.user, self.row.account])
            .map_err(|_| Error::SourceUnavailable)?;
        let row = rows
            .next()
            .map_err(|_| Error::SourceUnavailable)?
            .ok_or(Error::Changed)?;
        let observed: (String, String, i64, i64) = (
            row.get(0).map_err(|_| Error::Changed)?,
            row.get(1).map_err(|_| Error::Changed)?,
            row.get(2).map_err(|_| Error::Changed)?,
            row.get(3).map_err(|_| Error::Changed)?,
        );
        if rows.next().map_err(|_| Error::Changed)?.is_some()
            || observed.0 != "yandex"
            || observed.1 != self.row.credential
            || observed.2 != 1
            || observed.3 != 1
        {
            return Err(Error::Changed);
        }
        Ok(())
    }
}
impl ObservedYandexCatalog<'_, '_, '_, '_> {
    fn recheck(&self, db: &Connection) -> Result<(), Error> {
        self.source.recheck()?;
        if sync_ready(db, &self.source.row)? != self.prior_sync_ready
            || sync_ready(&self.source.store.connection, &self.source.row)? != self.prior_sync_ready
        {
            return Err(Error::Changed);
        }
        self.source.verify_writer_account(db)
    }
    fn stage_selected_catalog(
        &self,
        writer: &mut Connection,
    ) -> Result<ConnectedSlotRunReceipt, ConnectedSlotRunFailure> {
        let mut receipt = ConnectedSlotRunReceipt::default();
        self.recheck(writer)
            .map_err(|e| receipt.failure(scope_error(e)))?;
        let source = self.source;
        let first = self.prior_sync_ready.as_deref().is_none_or(str::is_empty);
        let chats = self
            .value
            .get("chats")
            .and_then(Value::as_array)
            .ok_or_else(|| receipt.failure(Failure::UnsupportedObservation))?;
        let mut projected = Vec::new();
        let mut peers = BTreeSet::new();
        // Pre-project the complete sealed catalog: unsupported media or
        // conflicting raw identities cannot leave a partial ready claim.
        for chat in chats {
            let chat = project_chat(&source.row.account, &source.record.guid, chat, first)
                .map_err(|e| receipt.failure(scope_error(e)))?;
            if !peers.insert(chat.peer.clone()) {
                return Err(receipt.failure(Failure::UnsupportedObservation));
            }
            projected.push(chat);
        }
        for chat in &projected {
            self.recheck(writer)
                .map_err(|e| receipt.failure(scope_error(e)))?;
            let key = format!("yandex:backfill:{}:{}", source.row.account, chat.peer);
            let prior = preference(&source.store.connection, &source.row.user, &key)
                .map_err(|e| receipt.failure(scope_error(e)))?;
            let account = SelectedIngressAccount::Yandex {
                account_ref: &source.row.account,
                credential_ref: &source.row.credential,
                peer_id: &chat.peer,
                own_guid: &source.record.guid,
            };
            let rows: Vec<_> = chat
                .rows
                .iter()
                .map(|r| CompleteTextIngressRow {
                    message: InboundMessageRow {
                        message_id: &r.message_id,
                        peer_id: &r.peer_id,
                        sender: &r.sender,
                        body: &r.body,
                        direction: &r.direction,
                        received_at: r.received_at,
                        sender_is_bot: r.sender_is_bot,
                        edited_at: (r.edited_at != 0.).then_some(r.edited_at),
                        provider_read: None,
                        provider_reply_to: "",
                        provider_thread_id: "",
                        reconciliation: r.reconciliation,
                        attachments_present: false,
                    },
                    sender_name: &r.sender_name,
                    conversation_title: &r.conversation_title,
                    conversation_kind: &r.conversation_kind,
                    attachments: &[],
                })
                .collect();
            let mut tx = writer
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|_| receipt.failure(Failure::IngressUnavailable))?;
            let staged = stage_complete_text_page(
                &mut tx,
                source.store,
                source.owner,
                account,
                &rows,
                SelectedPageCursor::YandexCatalog {
                    prior: prior.as_deref(),
                    timestamps: &chat.timestamps,
                },
                |db| {
                    self.recheck(db).map_err(|_| InboundWriteError::Scope)?;
                    if preference(&source.store.connection, &source.row.user, &key)
                        .map_err(|_| InboundWriteError::Scope)?
                        != prior
                    {
                        return Err(InboundWriteError::Scope);
                    }
                    Ok(())
                },
            );
            let staged = match staged {
                Ok(v) => v,
                Err(error) => {
                    tx.rollback()
                        .map_err(|_| receipt.failure(Failure::CommitOrReadbackFailed))?;
                    return Err(receipt.failure(match error {
                        InboundWriteError::Scope => Failure::CustodyChanged,
                        InboundWriteError::Unsupported => Failure::UnsupportedObservation,
                        _ => Failure::IngressUnavailable,
                    }));
                }
            };
            tx.commit()
                .map_err(|_| receipt.failure(Failure::CommitOrReadbackFailed))?;
            let durable = staged
                .verify_committed(writer, source.store, source.owner, account, |db| {
                    self.recheck(db).map_err(|_| InboundWriteError::Readback)
                })
                .map_err(|_| receipt.failure(Failure::CommitOrReadbackFailed))?;
            receipt.record_durable(durable);
            if rows.is_empty() {
                receipt.empty_pages += 1;
            }
        }
        if chats.is_empty() {
            receipt.empty_pages += 1;
        }
        // Deliberately no sync-ready, backfill-turn, last-poll or scheduler
        // full completion. The historical branch is a separate effect.
        Ok(receipt)
    }
}

/// Actual catalog phase only; not a completed poll scheduler slot. The
/// selected writer must already belong to this same configured owner.
pub(crate) fn run_selected_yandex_catalog<'a, 'owner, 'store>(
    store: &'store ReadStore,
    owner: &'owner VerifiedConfiguredOwner<'store>,
    slot: SelectedYandexSlot<'a, 'owner, 'store>,
    writer: &mut Connection,
) -> Result<ConnectedSlotRunReceipt, ConnectedSlotRunFailure> {
    let receipt = ConnectedSlotRunReceipt::default();
    let source =
        RetainedYandex::prepare(store, owner, slot).map_err(|e| receipt.failure(scope_error(e)))?;
    let selected = owner
        .current_identity(store)
        .map_err(|_| receipt.failure(Failure::CustodyChanged))?;
    if owner
        .observe_current_writer_identity(writer)
        .map_err(|_| receipt.failure(Failure::CustodyChanged))?
        != *selected
    {
        return Err(receipt.failure(Failure::CustodyChanged));
    }
    source
        .verify_writer_account(writer)
        .map_err(|e| receipt.failure(scope_error(e)))?;
    let page = source
        .observe_catalog()
        .map_err(|e| receipt.failure(scope_error(e)))?;
    page.stage_selected_catalog(writer)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_selected_catalog_projection_and_control_timestamp() {
        let entry = |stamp: u64, sender: &str, body: &str| json!({"ServerMessage":{"ServerMessageInfo":{"Timestamp":stamp,"From":{"Guid":sender,"DisplayName":"Fixture Author"}},"ClientMessage":{"Plain":{"Text":{"MessageText":body}}}}});
        let chat = json!({"ChatId":"0/0/fixture-room","ChatInfo":{"Name":"Fixture Group"},"Messages":[entry(1700000000000010,"fixture-self","answer"),entry(1700000000000009,"fixture-other","hello"),entry(1700000000000008,"fixture-other","")]});
        let page = project_chat("yandex:123", "fixture-self", &chat, true).unwrap();
        assert_eq!(page.timestamps.iter().min(), Some(&1700000000000008));
        assert_eq!(page.rows.len(), 2);
        assert_eq!(page.rows[0].direction, "outgoing");
        assert_eq!(
            page.rows[1].message_id,
            "yandex:123|0/0/fixture-room:1700000000000009"
        );
        assert_eq!(page.rows[1].conversation_kind, "group");
        assert!(page.rows[1].reconciliation);
        let mut unsupported = chat.clone();
        unsupported["Messages"][1]["ServerMessage"]["ClientMessage"]["Plain"]["Image"] =
            json!({"FileInfo":{}});
        assert!(project_chat("yandex:123", "fixture-self", &unsupported, true).is_err());
    }
}

//! Ordinary incoming Telegram passive ingress only. Actual authenticated
//! configured scope and primary-stage retained writer are mandatory at the
//! runtime entry. No listener/workspace emission, provider send, read ACK,
//! or invented durable cursor. The connector cursor is echoed only after
//! the exact durable message/version receipt.
use super::{
    apply_bound_row, message, BodyPolicy, InboundMessageRow, InboundWriteError, MessageState,
    StagedMessageRows,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Value};
use userio_core::telegram_passive_projection::{
    newer_edit_observed, project_passive_control, project_passive_incoming, PassiveTelegramIncoming,
};

type Error = InboundWriteError;
#[path = "configured_telegram_passive_ingress_state.rs"]
mod state;
#[path = "configured_telegram_voice_retry.rs"]
mod voice_retry;
use state::{
    check_room, create_room, display_label, observe_passive_profile, other_state,
    outgoing_provenance, policy, profile_requested, room, stage_outgoing_provenance,
    stage_passive_attachments, stage_passive_profile, OutgoingProvenance, PassiveOtherState,
    PassiveProfileEvidence, Room,
};

struct StagedPassive {
    user: String,
    account: String,
    stored_id: String,
    canonical: String,
    cursor: Option<String>,
    room: Room,
    message: MessageState,
    other: PassiveOtherState,
    accepted: bool,
    provenance: Option<OutgoingProvenance>,
    attachment_summary_invalidated: bool,
    profile_evidence: Option<PassiveProfileEvidence>,
    voice_retry: Option<voice_retry::Receipt>,
}
impl StagedPassive {
    fn verify(&self, db: &Connection) -> Result<(), Error> {
        if room(db, &self.user, &self.room.key, false)?.as_ref() != Some(&self.room)
            || message(db, &self.user, "telegram", &self.stored_id)?.as_ref() != Some(&self.message)
            || other_state(
                db,
                &self.user,
                &self.account,
                &self.stored_id,
                &self.room.id,
            )? != self.other
        {
            return Err(Error::Readback);
        }
        if self.attachment_summary_invalidated && db.query_row("SELECT EXISTS(SELECT 1 FROM main.conversation_summaries WHERE user_id=?1 COLLATE BINARY AND conversation_id=?2 COLLATE BINARY)",params![self.user,self.room.id],|r|r.get::<_,bool>(0))? {
            return Err(Error::Readback);
        }
        if let Some(expected) = &self.profile_evidence {
            let actual = observe_passive_profile(db, &self.user, &self.room.id, &expected.sender)?;
            if actual.profile != expected.profile || actual.contact != expected.contact {
                return Err(Error::Readback);
            }
        }
        if let Some(expected) = &self.provenance {
            if outgoing_provenance(db, &self.user, &self.account, &self.canonical)?.as_ref()
                != Some(expected)
            {
                return Err(Error::Readback);
            }
        }
        if let Some(receipt) = &self.voice_retry { receipt.verify(db)?; }
        if self.stored_id != self.canonical
            && message(db, &self.user, "telegram", &self.canonical)?.is_some()
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }
    fn response(&self) -> Value {
        let mut v = json!({"conversation_id":self.room.id,"accepted":self.accepted,"draft":null,"account_id":self.account,"message_id":self.canonical});
        if let Some(cursor) = &self.cursor {
            v["cursor"] = json!(cursor);
        }
        v
    }
}
// Only called after proving the exact selected owner, account, room,
// canonical/legacy message identity and immutable direction in the held
// transaction. Unchanged no-edit replay can merge ordinary metadata, but
// never acquire reconciliation edit authority or replace a stored body.
fn unchanged_outgoing_observation(
    prior: &MessageState,
    input: &PassiveTelegramIncoming,
    stored_id: &str,
    room: &Room,
    other: &PassiveOtherState,
) -> bool {
    input.outgoing_origin.is_some()
        && stored_id == input.message_id
        && prior.conversation == room.id
        && prior.direction == "outgoing"
        && prior.deleted_at.is_none()
        && prior.sender == input.sender
        && room.sender == prior.sender
        && room.kind == input.kind
        && !prior.sender_is_bot
        && prior.provider_reply_to.as_deref() == Some(input.reply_to.as_str())
        && prior.provider_thread_id.as_deref() == Some(input.thread_id.as_str())
        && input.provider_read.is_none()
        && input.profile.is_none()
        && input.sender_name.is_empty()
        && other.has_no_attachments()
        && prior.body == input.body
        && prior.received_at.is_finite()
        && prior.received_at > 0.0
        && input.received_at == prior.received_at
        && input.original_at == Some(prior.received_at)
        && prior.edited_at.is_none()
        && input.edited_at.is_none()
        && input.attachments.is_empty()
}

fn stage_passive(
    tx: &mut Transaction<'_>,
    user: &str,
    account: &str,
    input: &PassiveTelegramIncoming,
    now: f64,
    guard: impl FnOnce(&Connection) -> Result<(), Error>,
) -> Result<StagedPassive, Error> {
    if input.account != account
        || !now.is_finite()
        || tx.is_autocommit()
        || tx.is_readonly("main")?
    {
        return Err(Error::Scope);
    }
    let phase = tx.savepoint()?;
    let outgoing = input.outgoing_origin.is_some();
    let direction = if outgoing { "outgoing" } else { "incoming" };
    let key = format!("telegram:{account}:{}", input.peer);
    let existing_room = room(&phase, user, &key, false)?;
    let room_existed = existing_room.is_some();
    let mut room = match existing_room {
        Some(v) => {
            check_room(&phase, user, &v, account, &input.peer, &key)?;
            v
        }
        None => {
            if message(&phase, user, "telegram", &input.message_id)?.is_some() {
                return Err(Error::Conflict);
            }
            create_room(
                &phase,
                user,
                account,
                &input.peer,
                &key,
                &input.sender,
                input.kind,
                now,
            )?
        }
    };
    let canonical = message(&phase, user, "telegram", &input.message_id)?;
    let legacy = message(&phase, user, "telegram", &input.legacy_suffix)?
        .filter(|m| m.conversation == room.id);
    if canonical
        .as_ref()
        .is_some_and(|m| m.conversation != room.id)
        || canonical.is_some() && legacy.is_some()
    {
        return Err(Error::Conflict);
    }
    let (stored_id, prior) = if let Some(row) = legacy {
        (input.legacy_suffix.as_str(), Some(row))
    } else {
        (input.message_id.as_str(), canonical)
    };
    if prior
        .as_ref()
        .is_some_and(|p| p.direction != direction || p.deleted_at.is_some())
    {
        return Err(Error::Scope);
    }
    let mut other = other_state(&phase, user, account, stored_id, &room.id)?;
    if input.voice_retry_payload.is_some() && stored_id != input.message_id {
        return Err(Error::Unsupported);
    }
    if let Some(prior) = &prior {
        if input.voice_retry_payload.is_some() && other.completed_voice(&prior.body) {
            if prior.received_at != input.received_at { return Err(Error::Conflict); }
            let staged = StagedPassive {
                user: user.into(), account: account.into(), stored_id: stored_id.into(),
                canonical: input.message_id.clone(), cursor: input.cursor.clone(), room,
                message: prior.clone(), other, accepted: false, provenance: None,
                attachment_summary_invalidated: false, profile_evidence: None,
                voice_retry: voice_retry::stage(&phase,user,account,input,now,false,true)?,
            };
            guard(&phase)?; staged.verify(&phase)?; phase.commit()?;
            return Ok(staged);
        }
        if input.voice_retry_payload.is_some() && prior.body != input.body { return Err(Error::Conflict); }
        if newer_edit_observed(
            prior.received_at,
            prior.edited_at,
            input.original_at,
            input.edited_at,
        ) {
            let profile_evidence = if profile_requested(input) {
                Some(observe_passive_profile(
                    &phase,
                    user,
                    &room.id,
                    &prior.sender,
                )?)
            } else {
                None
            };
            let staged = StagedPassive {
                user: user.into(),
                account: account.into(),
                stored_id: stored_id.into(),
                canonical: input.message_id.clone(),
                cursor: input.cursor.clone(),
                room,
                message: prior.clone(),
                other,
                accepted: false,
                provenance: stage_outgoing_provenance(&phase, user, account, input, now)?,
                attachment_summary_invalidated: false,
                profile_evidence,
                voice_retry: None,
            };
            guard(&phase)?;
            staged.verify(&phase)?;
            phase.commit()?;
            return Ok(staged);
        }
    }
    let sender = if let Some(prior) = &prior {
        prior.sender.clone()
    } else if room_existed && input.sender == input.peer {
        display_label(&phase, user, &room)?
    } else {
        input.sender.clone()
    };
    let ordinary_outgoing_replay = prior.as_ref().is_some_and(|prior| {
        unchanged_outgoing_observation(prior, input, stored_id, &room, &other)
    });
    let _ = policy(&phase, user, &sender)?;
    if room.kind == "unknown" && input.kind != "unknown" {
        if phase.execute(
            include_str!("inbound_conversation_kind_promote.sql"),
            params![
                input.kind,
                user,
                room.id,
                room.source,
                room.account,
                room.peer
            ],
        )? != 1
        {
            return Err(Error::Conflict);
        }
        room.kind = input.kind.to_owned();
    }
    let watermark:Option<i64>=phase.query_row("SELECT CASE WHEN ?4 THEN outbox_max ELSE inbox_max END FROM main.telegram_read_state WHERE user_id=?1 AND account_ref=?2 AND peer_id=?3",params![user,account,input.peer,outgoing],|r|r.get(0)).optional()?;
    let native = input
        .legacy_suffix
        .rsplit_once(':')
        .and_then(|(_, v)| v.parse::<i64>().ok())
        .ok_or(Error::Scope)?;
    let provider_read = if watermark.is_some_and(|max| native <= max) {
        Some(true)
    } else {
        input.provider_read
    };
    let row = InboundMessageRow {
        message_id: stored_id,
        peer_id: &input.peer,
        sender: &sender,
        body: &input.body,
        direction,
        received_at: input.received_at,
        sender_is_bot: false,
        edited_at: input.edited_at,
        provider_read,
        provider_reply_to: &input.reply_to,
        provider_thread_id: &input.thread_id,
        reconciliation: outgoing && !ordinary_outgoing_replay,
        attachments_present: !input.attachments.is_empty(),
    };
    let mut receipt = StagedMessageRows {
        inserted: 0,
        existing: 0,
        metadata_changed: 0,
    };
    let effect = apply_bound_row(
        &phase,
        user,
        "telegram",
        account,
        &room.id,
        &row,
        &mut receipt,
        if ordinary_outgoing_replay {
            BodyPolicy::RequireUnchanged
        } else {
            BodyPolicy::LegacyOrdinary(now)
        },
    )?;
    if effect.state.body != input.body
        || effect.state.sender != sender
        || effect.state.direction != direction
    {
        return Err(Error::Readback);
    }
    if ordinary_outgoing_replay {
        // The only change allowed to the existing message is a positive read
        // observation from the selected account/peer watermark. Everything
        // else, including delivery receipt and reply/thread identity, remains
        // exactly the retained prior row.
        let mut expected = prior.as_ref().ok_or(Error::Readback)?.clone();
        if provider_read == Some(true) {
            expected.provider_read = Some(true);
        }
        if receipt.inserted != 0 || effect.body_changed || effect.state != expected {
            return Err(Error::Readback);
        }
    }
    let profile_evidence = stage_passive_profile(&phase, user, &room.id, &sender, input, now)?;
    let attachment_summary_invalidated =
        stage_passive_attachments(&phase, user, stored_id, &room.id, input, &mut other)?;
    let accepted = receipt.inserted == 1;
    let voice_retry = voice_retry::stage(&phase,user,account,input,now,accepted,false)?;
    let next_time = if accepted || effect.body_changed {
        now
    } else {
        room.updated
    };
    if room.sender != sender || room.updated != next_time {
        if phase.execute("UPDATE main.conversations SET sender=?1,updated_at=?2 WHERE user_id=?3 AND id=?4 AND source='telegram' AND account_ref=?5 AND peer_id=?6 AND sender=?7 AND updated_at=?8",params![sender,next_time,user,room.id,account,input.peer,room.sender,room.updated])?!=1{return Err(Error::Conflict);}
        room.sender = sender;
        room.updated = next_time;
    }
    let staged = StagedPassive {
        user: user.into(),
        account: account.into(),
        stored_id: stored_id.into(),
        canonical: input.message_id.clone(),
        cursor: input.cursor.clone(),
        room,
        message: effect.state,
        other,
        accepted,
        provenance: stage_outgoing_provenance(&phase, user, account, input, now)?,
        attachment_summary_invalidated,
        profile_evidence,
        voice_retry,
    };
    guard(&phase)?;
    staged.verify(&phase)?;
    phase.commit()?;
    Ok(staged)
}
#[path = "configured_telegram_passive_control.rs"]
mod control;
enum StagedReceipt {
    Incoming(StagedPassive),
    Control(control::StagedControl),
}
impl StagedReceipt {
    fn verify(&self, db: &Connection) -> Result<(), Error> {
        match self {
            Self::Incoming(v) => v.verify(db),
            Self::Control(v) => v.verify(db),
        }
    }
    fn response(&self) -> Value {
        match self {
            Self::Incoming(v) => v.response(),
            Self::Control(v) => v.response(),
        }
    }
}

#[cfg(all(unix, feature = "raw-http-transport"))]
use crate::{
    auth_startup_config::SelectedAuthStartup,
    owner_read_router::owner_accounts_projection::configured_telegram_account_read::ConfiguredPassiveInboundRegistry,
    read_process_startup::trusted_composition::ActivatedPrimaryStage,
};
#[cfg(all(unix, feature = "raw-http-transport"))]
pub(crate) enum PassiveIngressOutcome {
    NoConfiguredMatch,
    Committed(Value),
}
/// Internal exact primary-stage entry, not a public HTTP route. Nonmatching
/// configured credentials never mint another principal here.
#[cfg(all(unix, feature = "raw-http-transport"))]
pub(crate) fn commit_passive_telegram(
    primary: &mut ActivatedPrimaryStage,
    startup: &SelectedAuthStartup,
    method: &str,
    path: &str,
    authorization: &[&str],
    body: &Value,
) -> Result<PassiveIngressOutcome, Error> {
    commit_passive_telegram_with_body(primary, startup, method, path, authorization, || {
        Ok(body.clone())
    })
}
/// The raw pending reader is invoked only after selected connector auth and
/// actual same-primary scope proof. There is no generic fallback.
#[cfg(all(unix, feature = "raw-http-transport"))]
pub(crate) fn commit_passive_telegram_with_body(
    primary: &mut ActivatedPrimaryStage,
    startup: &SelectedAuthStartup,
    method: &str,
    path: &str,
    authorization: &[&str],
    read_body: impl FnOnce() -> Result<Value, Error>,
) -> Result<PassiveIngressOutcome, Error> {
    primary
        .with_primary(|store, writer| {
            let registry = ConfiguredPassiveInboundRegistry::select_current_process(startup, store)
                .map_err(|_| Error::Scope)?;
            let Some(auth) = registry
                .authenticate_passive_telegram(method, path, authorization)
                .map_err(|_| Error::Scope)?
            else {
                return Ok(PassiveIngressOutcome::NoConfiguredMatch);
            };
            auth.checked_writer_scope(store, writer)
                .map_err(|_| Error::Scope)?;
            let body = read_body()?;
            let at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| Error::Scope)?
                .as_secs_f64();
            let control = project_passive_control(&body).map_err(|_| Error::Unsupported)?;
            let projected = if control.is_none() {
                Some(project_passive_incoming(&body, at).map_err(|_| Error::Unsupported)?)
            } else {
                None
            };
            let (user, account) = auth
                .checked_writer_scope(store, writer)
                .map_err(|_| Error::Scope)?;
            let mut tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let guard = |db: &Connection| {
                auth.checked_writer_scope(store, db)
                    .map(|_| ())
                    .map_err(|_| Error::Scope)
            };
            let result = if let Some(control) = control {
                control::stage_control(&mut tx, user, account, control, at, guard)
                    .map(StagedReceipt::Control)
            } else {
                stage_passive(
                    &mut tx,
                    user,
                    account,
                    projected.as_ref().ok_or(Error::Unsupported)?,
                    at,
                    guard,
                )
                .map(StagedReceipt::Incoming)
            };
            let staged = match result {
                Ok(staged) => staged,
                Err(error) => {
                    tx.rollback().map_err(|_| Error::Readback)?;
                    return Err(error);
                }
            };
            tx.commit().map_err(|_| Error::Readback)?;
            auth.checked_writer_scope(store, writer)
                .map_err(|_| Error::Readback)?;
            let writer_read = writer.unchecked_transaction()?;
            let reader_read = store.connection.unchecked_transaction()?;
            staged.verify(&writer_read)?;
            staged.verify(&reader_read)?;
            reader_read.rollback()?;
            writer_read.rollback()?;
            auth.checked_writer_scope(store, writer)
                .map_err(|_| Error::Readback)?;
            Ok(PassiveIngressOutcome::Committed(staged.response()))
        })
        .map_err(|_| Error::Readback)?
}

#[cfg(test)]
#[path = "configured_telegram_passive_ingress_tests.rs"]
mod tests;

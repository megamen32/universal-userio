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
use sha2::{Digest, Sha256};
use userio_core::telegram_passive_projection::{
    newer_edit_observed, project_passive_control, project_passive_incoming, PassiveOutgoingOrigin,
    PassiveTelegramIncoming,
};

type Error = InboundWriteError;
#[derive(Clone, PartialEq)]
struct Room {
    id: String,
    key: String,
    source: String,
    account: String,
    peer: String,
    kind: String,
    route: String,
    sender: String,
    identity: Option<String>,
    mode: String,
    updated: f64,
}
fn room(db: &Connection, user: &str, key: &str, by_id: bool) -> Result<Option<Room>, Error> {
    let sql = if by_id {
        "SELECT id,conversation_key,source,account_ref,peer_id,conversation_kind,route_id,sender,identity_id,response_mode,updated_at FROM main.conversations WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY LIMIT 2"
    } else {
        "SELECT id,conversation_key,source,account_ref,peer_id,conversation_kind,route_id,sender,identity_id,response_mode,updated_at FROM main.conversations WHERE user_id=?1 COLLATE BINARY AND conversation_key=?2 COLLATE BINARY LIMIT 2"
    };
    let mut statement = db.prepare(sql)?;
    let mut rows = statement.query(params![user, key])?;
    let Some(r) = rows.next()? else {
        return Ok(None);
    };
    let value = Room {
        id: r.get(0)?,
        key: r.get(1)?,
        source: r.get(2)?,
        account: r.get(3)?,
        peer: r.get(4)?,
        kind: r.get(5)?,
        route: r.get(6)?,
        sender: r.get(7)?,
        identity: r.get(8)?,
        mode: r.get(9)?,
        updated: r.get(10)?,
    };
    if rows.next()?.is_some() || !value.updated.is_finite() {
        return Err(Error::Conflict);
    }
    Ok(Some(value))
}
fn check_room(
    db: &Connection,
    user: &str,
    v: &Room,
    account: &str,
    peer: &str,
    key: &str,
) -> Result<(), Error> {
    if v.source != "telegram"
        || v.account != account
        || v.peer != peer
        || v.key != key
        || v.route != "telegram"
        || v.id.is_empty()
        || !matches!(
            v.kind.as_str(),
            "direct" | "group" | "channel" | "unknown" | "telegram_bot"
        )
    {
        return Err(Error::Scope);
    }
    let alias:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM main.phone_conversation_aliases WHERE user_id=?1 AND old_id=?2)",params![user,v.id],|r|r.get(0))?;
    if alias {
        return Err(Error::Scope);
    }
    Ok(())
}
fn policy(db: &Connection, user: &str, sender: &str) -> Result<(Option<String>, String), Error> {
    let identity:Option<String>=db.query_row("SELECT identity_id FROM main.identities WHERE user_id=?1 COLLATE BINARY AND source='telegram' COLLATE BINARY AND external_id=?2 COLLATE BINARY",params![user,sender],|r|r.get(0)).optional()?;
    let rule: Option<(String, String)> = if let Some(id) = &identity {
        db.query_row("SELECT route_id,response_mode FROM main.reply_rules WHERE user_id=?1 COLLATE BINARY AND identity_id=?2 COLLATE BINARY AND source='telegram' COLLATE BINARY",params![user,id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?
    } else {
        None
    };
    let (route, mode) = rule.unwrap_or(("telegram".into(), "approve".into()));
    // The ordinary registered passive path is exactly Telegram route.
    // Other reply-route policies require their own selected effect contract.
    if route != "telegram" || mode.is_empty() {
        return Err(Error::Scope);
    }
    Ok((identity, mode))
}
fn display_label(db: &Connection, user: &str, room: &Room) -> Result<String, Error> {
    let name:Option<(String,i64)>=db.query_row("SELECT name,is_explicit FROM main.contact_names WHERE user_id=?1 AND source='telegram' AND sender=?2",params![user,room.sender],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    let profile:Option<(Option<String>,Option<String>,Option<String>,Option<String>)>=db.query_row("SELECT username,first_name,last_name,phone FROM main.search_profiles WHERE user_id=?1 AND conversation_id=?2",params![user,room.id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
    if let Some((label, 1)) = &name {
        if !label.is_empty() {
            return Ok(label.clone());
        }
    }
    let mut label = String::new();
    if let Some((username, first, last, phone)) = profile {
        label = [first, last]
            .into_iter()
            .flatten()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if label.is_empty() {
            if let Some(username) = username.filter(|s| !s.trim().is_empty()) {
                label = format!("@{}", username.trim().trim_start_matches('@'));
            } else if let Some(phone) = phone {
                label = phone.trim().to_owned();
            }
        }
    }
    if label.is_empty() {
        label = name
            .map(|v| v.0)
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| room.sender.clone());
    }
    Ok(label)
}
fn create_room(
    db: &Connection,
    user: &str,
    account: &str,
    peer: &str,
    key: &str,
    sender: &str,
    kind: &str,
    now: f64,
) -> Result<Room, Error> {
    let (identity, mode) = policy(db, user, sender)?;
    let digest = format!("{:x}", Sha256::digest(format!("{user}\0{key}").as_bytes()));
    let id = format!("conv_{}", &digest[..24]);
    let alternate:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM main.conversations WHERE user_id=?1 AND source='telegram' AND account_ref=?2 AND peer_id=?3)",params![user,account,peer],|r|r.get(0))?;
    if alternate || room(db, user, &id, true)?.is_some() {
        return Err(Error::Conflict);
    }
    if db.execute(
        include_str!("inbound_conversation_insert.sql"),
        params![
            user, id, key, "telegram", "telegram", sender, identity, mode, now, kind, peer, account
        ],
    )? != 1
    {
        return Err(Error::Conflict);
    }
    // Preserve the actual legacy deny-only migration for first contact.
    let deny:Option<String>=db.query_row("SELECT COALESCE(x.reason,r.reason,'legacy Telegram ignore') FROM main.conversations c LEFT JOIN main.workspace_exclusions x ON x.user_id=c.user_id AND x.conversation_id=c.id LEFT JOIN main.workspace_chat_rules r ON r.user_id=c.user_id AND r.conversation_id=c.id WHERE c.user_id=?1 AND c.source='telegram' AND c.account_ref='' AND c.peer_id=?2 AND c.id!=?3 AND (x.conversation_id IS NOT NULL OR r.action='ignore') ORDER BY c.updated_at DESC LIMIT 1",params![user,peer,id],|r|r.get(0)).optional()?;
    if let Some(reason) = deny {
        let reason = if reason.is_empty() {
            "legacy Telegram ignore".to_owned()
        } else {
            reason
        };
        if db.execute("INSERT OR IGNORE INTO main.workspace_exclusions(user_id,conversation_id,source,reason,created_at,updated_at) VALUES(?1,?2,'telegram',?3,?4,?4)",params![user,id,reason,now])?!=1
            || db.execute("INSERT OR IGNORE INTO main.workspace_chat_rules(user_id,conversation_id,action,reason,created_at,updated_at) VALUES(?1,?2,'ignore',?3,?4,?4)",params![user,id,reason,now])?!=1{return Err(Error::Conflict);}
        let actual:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM main.workspace_exclusions WHERE user_id=?1 AND conversation_id=?2 AND source='telegram' AND reason=?3) AND EXISTS(SELECT 1 FROM main.workspace_chat_rules WHERE user_id=?1 AND conversation_id=?2 AND action='ignore' AND reason=?3)",params![user,id,reason],|r|r.get(0))?;
        if !actual {
            return Err(Error::Readback);
        }
    }
    let v = room(db, user, key, false)?.ok_or(Error::Readback)?;
    if v.id != id
        || v.sender != sender
        || v.kind != kind
        || v.identity != identity
        || v.mode != mode
        || v.updated != now
    {
        return Err(Error::Readback);
    }
    check_room(db, user, &v, account, peer, key)?;
    Ok(v)
}
type PassiveAttachmentRow = (
    i64,
    String,
    String,
    String,
    Option<i64>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);
#[derive(PartialEq)]
struct PassiveOtherState {
    workspace: Option<(i64, String, i64, i64, f64)>,
    listener: Option<(String, f64, Option<f64>)>,
    attachments: Vec<PassiveAttachmentRow>,
    exclusion: Option<(String, String, f64, f64)>,
    chat_rule: Option<(String, String, f64, f64)>,
}
fn other_state(
    db: &Connection,
    user: &str,
    account: &str,
    id: &str,
    cid: &str,
) -> Result<PassiveOtherState, Error> {
    let workspace=db.query_row("SELECT seq,conversation_id,eligible,reconciled,queued_at FROM main.workspace_events WHERE user_id=?1 AND source='telegram' AND message_id=?2",params![user,id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?;
    let exists:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='table' AND name='post_ingress_listener_queue')",[],|r|r.get(0))?;
    let listener = if exists {
        db.query_row("SELECT conversation_id,created_at,auto_reply_done_at FROM main.post_ingress_listener_queue WHERE user_id=?1 AND source='telegram' AND account_ref=?2 AND message_id=?3",params![user,account,id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?
    } else {
        None
    };
    let mut statement=db.prepare("SELECT idx,kind,content_type,filename,size,src,attachment_id,provider_ref,transcript,transcription_status,transcription_model,provider_media_id FROM main.message_attachments WHERE user_id=?1 AND source='telegram' AND message_id=?2 ORDER BY idx")?;
    let attachments = statement
        .query_map(params![user, id], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
                r.get(9)?,
                r.get(10)?,
                r.get(11)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let exclusion=db.query_row("SELECT source,reason,created_at,updated_at FROM main.workspace_exclusions WHERE user_id=?1 AND conversation_id=?2",params![user,cid],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
    let chat_rule=db.query_row("SELECT action,reason,created_at,updated_at FROM main.workspace_chat_rules WHERE user_id=?1 AND conversation_id=?2",params![user,cid],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
    Ok(PassiveOtherState {
        workspace,
        listener,
        attachments,
        exclusion,
        chat_rule,
    })
}
/// Legacy ordinary scoped per-ordinal replacement. Only metadata-only
/// actual native producer descriptors are admitted; existing enriched rows refuse.
fn stage_passive_attachments(
    db: &Connection,
    user: &str,
    stored_id: &str,
    cid: &str,
    input: &PassiveTelegramIncoming,
    other: &mut PassiveOtherState,
) -> Result<bool, Error> {
    if input.attachments.is_empty() {
        return Ok(false);
    }
    if input.outgoing_origin.is_some() || stored_id != input.message_id {
        return Err(Error::Unsupported);
    }
    let parent = message(db, user, "telegram", stored_id)?.ok_or(Error::Readback)?;
    if parent.conversation != cid || parent.direction != "incoming" {
        return Err(Error::Scope);
    }
    let mut changed = false;
    for attachment in &input.attachments {
        let next: PassiveAttachmentRow = (
            attachment.idx,
            attachment.kind.clone(),
            attachment.content_type.clone(),
            attachment.filename.clone(),
            attachment.size,
            None,
            None,
            None,
            None,
            None,
            None,
            attachment.provider_media_id.clone(),
        );
        let index = other
            .attachments
            .iter()
            .position(|row| row.0 == attachment.idx);
        if let Some(position) = index {
            let prior = &other.attachments[position];
            if prior == &next {
                continue;
            }
            if prior.5.is_some()
                || prior.6.is_some()
                || prior.7.is_some()
                || prior.8.is_some()
                || prior.9.is_some()
                || prior.10.is_some()
            {
                return Err(Error::Unsupported);
            }
        }
        if db.execute(
            crate::attachment_upsert_source::UPSERT_ATTACHMENT,
            params![
                user, "telegram", stored_id, next.0, next.1, next.2, next.3, next.4, next.5,
                next.6, next.7, next.8, next.9, next.10, next.11
            ],
        )? != 1
        {
            return Err(Error::Conflict);
        }
        if let Some(position) = index {
            other.attachments[position] = next;
        } else {
            other.attachments.push(next);
        }
        changed = true;
    }
    other.attachments.sort_by_key(|row| row.0);
    if changed {
        db.execute("DELETE FROM main.conversation_summaries WHERE user_id=?1 COLLATE BINARY AND conversation_id=?2 COLLATE BINARY",params![user,cid])?;
    }
    Ok(changed)
}
type SearchProfileRow = [Option<String>; 4];
type ContactNameRow = (String, i64, f64);
/// Profile locator is the already selected conversation, never a caller
/// supplied key; contact name uses the exact durable message sender.
struct PassiveProfileEvidence {
    sender: String,
    profile: Option<SearchProfileRow>,
    contact: Option<ContactNameRow>,
}
fn observe_passive_profile(
    db: &Connection,
    user: &str,
    cid: &str,
    sender: &str,
) -> Result<PassiveProfileEvidence, Error> {
    let mut statement=db.prepare("SELECT username,first_name,last_name,phone FROM main.search_profiles WHERE user_id=?1 COLLATE BINARY AND conversation_id=?2 COLLATE BINARY LIMIT 2")?;
    let mut rows = statement.query(params![user, cid])?;
    let profile = rows
        .next()?
        .map(|r| Ok::<_, rusqlite::Error>([r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?]))
        .transpose()?;
    if rows.next()?.is_some() {
        return Err(Error::Conflict);
    }
    let mut statement=db.prepare("SELECT name,is_explicit,updated_at FROM main.contact_names WHERE user_id=?1 COLLATE BINARY AND source='telegram' AND sender=?2 COLLATE BINARY LIMIT 2")?;
    let mut rows = statement.query(params![user, sender])?;
    let contact = rows
        .next()?
        .map(|r| Ok::<_, rusqlite::Error>((r.get(0)?, r.get::<_, i64>(1)?, r.get::<_, f64>(2)?)))
        .transpose()?;
    if rows.next()?.is_some()
        || contact
            .as_ref()
            .is_some_and(|(_, explicit, at)| !matches!(*explicit, 0 | 1) || !at.is_finite())
    {
        return Err(Error::Conflict);
    }
    Ok(PassiveProfileEvidence {
        sender: sender.into(),
        profile,
        contact,
    })
}
fn profile_requested(input: &PassiveTelegramIncoming) -> bool {
    input.profile.is_some() || !input.sender_name.is_empty()
}
fn stage_passive_profile(
    db: &Connection,
    user: &str,
    cid: &str,
    sender: &str,
    input: &PassiveTelegramIncoming,
    now: f64,
) -> Result<Option<PassiveProfileEvidence>, Error> {
    if !profile_requested(input) {
        return Ok(None);
    }
    if input.outgoing_origin.is_some() {
        return Err(Error::Scope);
    }
    let mut expected = observe_passive_profile(db, user, cid, sender)?;
    if let Some(fields) = &input.profile {
        let values = [
            &fields.username,
            &fields.first_name,
            &fields.last_name,
            &fields.phone,
        ];
        if values.iter().any(|value| !value.is_empty()) {
            // Legacy tuple comparison is SQL three-valued: a NULL alone
            // cannot license replacement, but any concrete differing field can.
            let changed = expected.profile.as_ref().map_or(true, |old| {
                old.iter()
                    .zip(values)
                    .any(|(before, after)| before.as_ref().is_some_and(|v| v != after))
            });
            let count=db.execute("INSERT INTO main.search_profiles(user_id,conversation_id,username,first_name,last_name,phone) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(user_id,conversation_id) DO UPDATE SET username=excluded.username,first_name=excluded.first_name,last_name=excluded.last_name,phone=excluded.phone WHERE (username,first_name,last_name,phone)!=(excluded.username,excluded.first_name,excluded.last_name,excluded.phone)",
                params![user,cid,fields.username,fields.first_name,fields.last_name,fields.phone])?;
            if count != if changed { 1 } else { 0 } {
                return Err(Error::Readback);
            }
            if changed {
                expected.profile = Some(values.map(|value| Some((*value).clone())));
            }
        }
    }
    if !input.sender_name.is_empty()
        && expected
            .contact
            .as_ref()
            .map_or(true, |(name, explicit, _)| {
                *explicit == 0 && name != &input.sender_name
            })
    {
        if db.execute("INSERT INTO main.contact_names(user_id,source,sender,name,updated_at,is_explicit) VALUES(?1,'telegram',?2,?3,?4,0) ON CONFLICT(user_id,source,sender) DO UPDATE SET name=excluded.name,updated_at=excluded.updated_at WHERE contact_names.is_explicit=0",params![user,sender,input.sender_name,now])?!=1{return Err(Error::Conflict);}
        expected.contact = Some((input.sender_name.clone(), 0, now));
    }
    let actual = observe_passive_profile(db, user, cid, sender)?;
    if actual.profile != expected.profile || actual.contact != expected.contact {
        return Err(Error::Readback);
    }
    Ok(Some(expected))
}
#[derive(PartialEq)]
struct OutgoingProvenance {
    origin: String,
    received: f64,
}
fn outgoing_provenance(
    db: &Connection,
    user: &str,
    account: &str,
    canonical: &str,
) -> Result<Option<OutgoingProvenance>, Error> {
    let mut statement=db.prepare("SELECT origin,received_at FROM main.telegram_passive_events WHERE user_id=?1 COLLATE BINARY AND account_ref=?2 COLLATE BINARY AND kind='new_message' AND event_key=?3 COLLATE BINARY LIMIT 2")?;
    let mut rows = statement.query(params![user, account, canonical])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let value = OutgoingProvenance {
        origin: row.get(0)?,
        received: row.get(1)?,
    };
    if rows.next()?.is_some()
        || !matches!(value.origin.as_str(), "connector" | "unattributed")
        || !value.received.is_finite()
    {
        return Err(Error::Conflict);
    }
    Ok(Some(value))
}
/// Exact legacy outgoing observation, not an outbound delivery receipt.
fn stage_outgoing_provenance(
    db: &Connection,
    user: &str,
    account: &str,
    input: &PassiveTelegramIncoming,
    now: f64,
) -> Result<Option<OutgoingProvenance>, Error> {
    let Some(origin) = input.outgoing_origin else {
        return Ok(None);
    };
    let canonical = &input.message_id;
    db.execute_batch("CREATE TABLE IF NOT EXISTS main.telegram_passive_events(user_id TEXT,account_ref TEXT,kind TEXT,event_key TEXT,origin TEXT,received_at REAL,PRIMARY KEY(user_id,account_ref,kind,event_key))")?;
    let before = outgoing_provenance(db, user, account, canonical)?;
    let expected = match before {
        None => {
            if db.execute("INSERT INTO main.telegram_passive_events(user_id,account_ref,kind,event_key,origin,received_at) VALUES(?1,?2,'new_message',?3,?4,?5)",params![user,account,canonical,origin.as_str(),now])?!=1{return Err(Error::Conflict);}
            OutgoingProvenance {
                origin: origin.as_str().into(),
                received: now,
            }
        }
        Some(mut prior) => {
            if origin == PassiveOutgoingOrigin::Connector && prior.origin == "unattributed" {
                if db.execute("UPDATE main.telegram_passive_events SET origin='connector' WHERE user_id=?1 COLLATE BINARY AND account_ref=?2 COLLATE BINARY AND kind='new_message' AND event_key=?3 COLLATE BINARY AND origin='unattributed' AND received_at=?4",params![user,account,canonical,prior.received])?!=1{return Err(Error::Conflict);}
                prior.origin = "connector".into();
            }
            prior
        }
    };
    if outgoing_provenance(db, user, account, canonical)?.as_ref() != Some(&expected) {
        return Err(Error::Readback);
    }
    Ok(Some(expected))
}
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
    if let Some(prior) = &prior {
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
        reconciliation: outgoing,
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
        BodyPolicy::LegacyOrdinary(now),
    )?;
    if effect.state.body != input.body
        || effect.state.sender != sender
        || effect.state.direction != direction
    {
        return Err(Error::Readback);
    }
    let profile_evidence = stage_passive_profile(&phase, user, &room.id, &sender, input, now)?;
    let attachment_summary_invalidated =
        stage_passive_attachments(&phase, user, stored_id, &room.id, input, &mut other)?;
    let accepted = receipt.inserted == 1;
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

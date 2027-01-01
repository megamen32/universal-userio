//! Scoped conversation, auxiliary state, attachment, profile and outgoing evidence.
use super::{message, Error};
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use userio_core::telegram_passive_projection::{PassiveOutgoingOrigin, PassiveTelegramIncoming};

#[derive(Clone, PartialEq)]
pub(super) struct Room {
    pub(super) id: String,
    pub(super) key: String,
    pub(super) source: String,
    pub(super) account: String,
    pub(super) peer: String,
    pub(super) kind: String,
    route: String,
    pub(super) sender: String,
    identity: Option<String>,
    mode: String,
    pub(super) updated: f64,
}
pub(super) fn room(
    db: &Connection,
    user: &str,
    key: &str,
    by_id: bool,
) -> Result<Option<Room>, Error> {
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
pub(super) fn check_room(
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
pub(super) fn policy(
    db: &Connection,
    user: &str,
    sender: &str,
) -> Result<(Option<String>, String), Error> {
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
pub(super) fn display_label(db: &Connection, user: &str, room: &Room) -> Result<String, Error> {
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
pub(super) fn create_room(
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
pub(super) struct PassiveOtherState {
    workspace: Option<(i64, String, i64, i64, f64)>,
    listener: Option<(String, f64, Option<f64>)>,
    attachments: Vec<PassiveAttachmentRow>,
    exclusion: Option<(String, String, f64, f64)>,
    chat_rule: Option<(String, String, f64, f64)>,
}
impl PassiveOtherState {
    pub(super) fn has_no_attachments(&self) -> bool {
        self.attachments.is_empty()
    }
    pub(super) fn completed_voice(&self, body: &str) -> bool {
        matches!(self.attachments.as_slice(), [row] if row.0 == 0 && row.1 == "voice"
            && row.9.as_deref() == Some("completed")
            && row.8.as_deref().is_some_and(|text| !text.is_empty()
                && body.strip_prefix("[Voice message]\n").is_some_and(|actual|
                    // Legacy Python stores transcript[:32000], counting Unicode characters.
                    actual.chars().take(32_000).eq(text.chars()))))
    }

}
pub(super) fn other_state(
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
pub(super) fn stage_passive_attachments(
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
            input.voice_retry_payload.as_ref().map(|_| "retryable".to_owned()),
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
            // Legacy pending attachments may already hold the same opaque
            // private reference. Keep that existing row; never write a new raw ref.
            if let Some(payload) = &input.voice_retry_payload {
                let mut legacy = next.clone();
                legacy.7 = payload["event"]["message"]["media"]["media_handle"].as_str().map(str::to_owned);
                if prior == &legacy { continue; }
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
pub(super) type SearchProfileRow = [Option<String>; 4];
pub(super) type ContactNameRow = (String, i64, f64);
/// Profile locator is the already selected conversation, never a caller
/// supplied key; contact name uses the exact durable message sender.
pub(super) struct PassiveProfileEvidence {
    pub(super) sender: String,
    pub(super) profile: Option<SearchProfileRow>,
    pub(super) contact: Option<ContactNameRow>,
}
pub(super) fn observe_passive_profile(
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
pub(super) fn profile_requested(input: &PassiveTelegramIncoming) -> bool {
    input.profile.is_some() || !input.sender_name.is_empty()
}
pub(super) fn stage_passive_profile(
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
pub(super) struct OutgoingProvenance {
    origin: String,
    received: f64,
}
pub(super) fn outgoing_provenance(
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
pub(super) fn stage_outgoing_provenance(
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

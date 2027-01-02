//! Actual passive Telegram control events. No provider read acknowledgement
//! or send. The connector cursor is echoed only after scoped durable readback.
use super::{message, Error, MessageState};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use userio_core::telegram_passive_projection::PassiveTelegramControl;

#[derive(Clone, PartialEq)]
struct Watermark {
    inbox: i64,
    outbox: i64,
    unread: Option<i64>,
    observed: Option<f64>,
}
fn watermark(
    db: &Connection,
    user: &str,
    account: &str,
    peer: &str,
) -> Result<Option<Watermark>, Error> {
    let mut statement=db.prepare("SELECT inbox_max,outbox_max,unread_count,unread_observed_at FROM main.telegram_read_state WHERE user_id=?1 COLLATE BINARY AND account_ref=?2 COLLATE BINARY AND peer_id=?3 COLLATE BINARY LIMIT 2")?;
    let mut rows = statement.query(params![user, account, peer])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let value = Watermark {
        inbox: row.get(0)?,
        outbox: row.get(1)?,
        unread: row.get(2)?,
        observed: row.get(3)?,
    };
    if rows.next()?.is_some()
        || value.inbox < 0
        || value.outbox < 0
        || value.unread.is_some_and(|v| v < 0)
        || value.observed.is_some_and(|v| !v.is_finite())
    {
        return Err(Error::Conflict);
    }
    Ok(Some(value))
}
fn conversation_id(
    db: &Connection,
    user: &str,
    account: &str,
    peer: &str,
) -> Result<Option<String>, Error> {
    let mut statement=db.prepare("SELECT id FROM main.conversations WHERE user_id=?1 COLLATE BINARY AND source='telegram' COLLATE BINARY AND account_ref=?2 COLLATE BINARY AND peer_id=?3 COLLATE BINARY LIMIT 2")?;
    let mut rows = statement.query(params![user, account, peer])?;
    let first = rows.next()?.map(|r| r.get::<_, String>(0)).transpose()?;
    if rows.next()?.is_some() || first.as_ref().is_some_and(String::is_empty) {
        return Err(Error::Conflict);
    }
    Ok(first)
}
fn outgoing_rows(
    db: &Connection,
    user: &str,
    account: &str,
    peer: &str,
    cid: Option<&str>,
) -> Result<BTreeMap<String, (i64, MessageState)>, Error> {
    let Some(cid) = cid else {
        return Ok(BTreeMap::new());
    };
    let legacy = format!("{peer}:");
    let canonical = format!("{account}|{peer}:");
    let mut statement=db.prepare("SELECT message_id FROM main.messages WHERE user_id=?1 COLLATE BINARY AND source='telegram' COLLATE BINARY AND conversation_id=?2 COLLATE BINARY AND direction='outgoing' COLLATE BINARY")?;
    let mut rows = statement.query(params![user, cid])?;
    let mut result = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let Some(native) = id
            .strip_prefix(&legacy)
            .or_else(|| id.strip_prefix(&canonical))
        else {
            continue;
        };
        let native_id = native
            .parse::<i64>()
            .ok()
            .filter(|v| *v > 0 && v.to_string() == native)
            .ok_or(Error::Scope)?;
        let state = message(db, user, "telegram", &id)?.ok_or(Error::Readback)?;
        if state.conversation != cid
            || state.direction != "outgoing"
            || result.insert(id, (native_id, state)).is_some()
        {
            return Err(Error::Conflict);
        }
    }
    Ok(result)
}
#[derive(Clone, PartialEq)]
struct GapEvent {
    origin: String,
    received: f64,
}
fn gap_event(
    db: &Connection,
    user: &str,
    account: &str,
    cursor: &str,
) -> Result<Option<GapEvent>, Error> {
    let mut statement=db.prepare("SELECT origin,received_at FROM main.telegram_passive_events WHERE user_id=?1 COLLATE BINARY AND account_ref=?2 COLLATE BINARY AND kind='gap_detected' AND event_key=?3 COLLATE BINARY LIMIT 2")?;
    let mut rows = statement.query(params![user, account, cursor])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let value = GapEvent {
        origin: row.get(0)?,
        received: row.get(1)?,
    };
    if rows.next()?.is_some() || !value.received.is_finite() {
        return Err(Error::Conflict);
    }
    Ok(Some(value))
}
fn gap_peers(db: &Connection, user: &str, account: &str) -> Result<BTreeMap<String, i64>, Error> {
    // Actual legacy account-specific known peer locator, no provider query.
    let mut statement=db.prepare("SELECT c.peer_id,MAX(CAST(substr(m.message_id,length(rtrim(m.message_id,'0123456789'))+1) AS INTEGER)) FROM main.conversations c JOIN main.messages m ON c.id=m.conversation_id AND m.user_id=c.user_id WHERE c.user_id=?1 AND c.account_ref=?2 AND c.source='telegram' AND c.route_id='telegram' GROUP BY c.peer_id")?;
    let mut rows = statement.query(params![user, account])?;
    let mut peers = BTreeMap::new();
    while let Some(r) = rows.next()? {
        let peer: String = r.get(0)?;
        let latest: i64 = r.get(1)?;
        if peers.insert(peer, latest).is_some() {
            return Err(Error::Conflict);
        }
    }
    Ok(peers)
}
enum ControlEffect {
    Outbox {
        peer: String,
        state: Watermark,
        conversation: Option<String>,
        messages: BTreeMap<String, (i64, MessageState)>,
    },
    Gap {
        event: GapEvent,
        peers: BTreeMap<String, i64>,
    },
}
pub(super) struct StagedControl {
    user: String,
    account: String,
    cursor: String,
    effect: ControlEffect,
}
impl StagedControl {
    pub(super) fn verify(&self, db: &Connection) -> Result<(), Error> {
        match &self.effect {
            ControlEffect::Outbox {
                peer,
                state,
                conversation,
                messages,
            } => {
                if watermark(db, &self.user, &self.account, peer)?.as_ref() != Some(state)
                    || conversation_id(db, &self.user, &self.account, peer)? != *conversation
                    || outgoing_rows(db, &self.user, &self.account, peer, conversation.as_deref())?
                        != *messages
                {
                    return Err(Error::Readback);
                }
            }
            ControlEffect::Gap { event, peers } => {
                if gap_event(db, &self.user, &self.account, &self.cursor)?.as_ref() != Some(event)
                    || gap_peers(db, &self.user, &self.account)? != *peers
                {
                    return Err(Error::Readback);
                }
            }
        }
        Ok(())
    }
    pub(super) fn response(&self) -> Value {
        let mut result = json!({"account_id":self.account,"cursor":self.cursor});
        if let ControlEffect::Gap { peers, .. } = &self.effect {
            result["peers"] = json!(peers);
        }
        result
    }
}
pub(super) fn stage_control(
    tx: &mut Transaction<'_>,
    user: &str,
    account: &str,
    control: PassiveTelegramControl,
    now: f64,
    guard: impl FnOnce(&Connection) -> Result<(), Error>,
) -> Result<StagedControl, Error> {
    if tx.is_autocommit() || tx.is_readonly("main")? || !now.is_finite() {
        return Err(Error::Scope);
    }
    let phase = tx.savepoint()?;
    let (cursor, effect) = match control {
        PassiveTelegramControl::OutboxRead {
            account: claimed,
            cursor,
            peer,
            maximum,
        } => {
            if claimed != account || !account.starts_with("telegram:") {
                return Err(Error::Scope);
            }
            let prior = watermark(&phase, user, account, &peer)?;
            let next = Watermark {
                inbox: prior.as_ref().map_or(0, |v| v.inbox),
                outbox: prior
                    .as_ref()
                    .map_or(0, |v| v.outbox)
                    .max(maximum.unwrap_or(0)),
                unread: prior.as_ref().and_then(|v| v.unread),
                observed: prior.as_ref().and_then(|v| v.observed),
            };
            if prior.as_ref() != Some(&next) {
                let changed = if let Some(old) = prior {
                    phase.execute("UPDATE main.telegram_read_state SET outbox_max=?1 WHERE user_id=?2 AND account_ref=?3 AND peer_id=?4 AND inbox_max=?5 AND outbox_max=?6 AND unread_count IS ?7 AND unread_observed_at IS ?8",params![next.outbox,user,account,peer,old.inbox,old.outbox,old.unread,old.observed])?
                } else {
                    phase.execute("INSERT INTO main.telegram_read_state(user_id,account_ref,peer_id,inbox_max,outbox_max,unread_count,unread_observed_at) VALUES(?1,?2,?3,?4,?5,?6,?7)",params![user,account,peer,next.inbox,next.outbox,next.unread,next.observed])?
                };
                if changed != 1 {
                    return Err(Error::Conflict);
                }
            }
            let conversation = conversation_id(&phase, user, account, &peer)?;
            let mut messages =
                outgoing_rows(&phase, user, account, &peer, conversation.as_deref())?;
            if let Some(maximum) = maximum {
                for (id, (native, state)) in &mut messages {
                    if *native <= maximum && state.provider_read != Some(true) {
                        if phase.execute("UPDATE main.messages SET provider_read=1 WHERE user_id=?1 COLLATE BINARY AND source='telegram' COLLATE BINARY AND message_id=?2 COLLATE BINARY AND conversation_id=?3 COLLATE BINARY AND direction='outgoing' COLLATE BINARY AND COALESCE(provider_read,0)=0",params![user,id,state.conversation])?!=1{return Err(Error::Conflict);}
                        state.provider_read = Some(true);
                    }
                }
            }
            (
                cursor,
                ControlEffect::Outbox {
                    peer,
                    state: next,
                    conversation,
                    messages,
                },
            )
        }
        PassiveTelegramControl::GapDetected {
            account: claimed,
            cursor,
        } => {
            if claimed != account {
                return Err(Error::Scope);
            }
            let peers = gap_peers(&phase, user, account)?;
            phase.execute_batch("CREATE TABLE IF NOT EXISTS main.telegram_passive_events(user_id TEXT,account_ref TEXT,kind TEXT,event_key TEXT,origin TEXT,received_at REAL,PRIMARY KEY(user_id,account_ref,kind,event_key))")?;
            let event = if let Some(prior) = gap_event(&phase, user, account, &cursor)? {
                prior
            } else {
                if phase.execute("INSERT INTO main.telegram_passive_events(user_id,account_ref,kind,event_key,origin,received_at) VALUES(?1,?2,'gap_detected',?3,'incomplete',?4)",params![user,account,cursor,now])?!=1{return Err(Error::Conflict);}
                GapEvent {
                    origin: "incomplete".into(),
                    received: now,
                }
            };
            (cursor, ControlEffect::Gap { event, peers })
        }
    };
    let staged = StagedControl {
        user: user.into(),
        account: account.into(),
        cursor,
        effect,
    };
    guard(&phase)?;
    staged.verify(&phase)?;
    phase.commit()?;
    Ok(staged)
}

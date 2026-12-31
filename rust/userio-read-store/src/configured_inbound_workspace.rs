//! Exact ordinary existing-conversation presentation and workspace event
//! effects. This neither grants workspace permission nor dispatches a job.
use super::{CompleteTextIngressRow, InboundWriteError, SelectedIngressAccount};
use rusqlite::{params, Connection, OptionalExtension};

#[derive(Clone, PartialEq)]
pub(super) struct ConversationState {
    sender: String,
    updated_at: f64,
    kind: String,
    source: String,
    account: String,
    peer: String,
    key: String,
    route: String,
    identity: Option<String>,
    mode: String,
}
pub(super) fn conversation_state(
    db: &Connection,
    owner: &str,
    cid: &str,
) -> Result<ConversationState, InboundWriteError> {
    let alias:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM main.phone_conversation_aliases WHERE user_id=?1 AND old_id=?2)",params![owner,cid],|r|r.get(0))?;
    if alias {
        return Err(InboundWriteError::Unsupported);
    }
    let state=db.query_row("SELECT sender,updated_at,conversation_kind,source,account_ref,peer_id,conversation_key,route_id,identity_id,response_mode FROM main.conversations WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY",params![owner,cid],|r|Ok(ConversationState{sender:r.get(0)?,updated_at:r.get(1)?,kind:r.get(2)?,source:r.get(3)?,account:r.get(4)?,peer:r.get(5)?,key:r.get(6)?,route:r.get(7)?,identity:r.get(8)?,mode:r.get(9)?}))?;
    if !state.updated_at.is_finite() {
        return Err(InboundWriteError::Conflict);
    }
    Ok(state)
}
fn setting(db: &Connection, owner: &str, key: &str) -> Result<Option<String>, InboundWriteError> {
    Ok(db.query_row("SELECT value FROM main.user_preferences WHERE user_id=?1 COLLATE BINARY AND key=?2 COLLATE BINARY",params![owner,key],|r|r.get(0)).optional()?)
}
fn default_enabled(db: &Connection, owner: &str, kind: &str) -> Result<bool, InboundWriteError> {
    let default = kind == "direct";
    let value:Option<i64>=db.query_row("SELECT enabled FROM main.workspace_policy_defaults WHERE user_id=?1 AND conversation_kind=?2",params![owner,kind],|r|r.get(0)).optional()?;
    match value {
        None => Ok(default),
        Some(0) => Ok(false),
        Some(1) => Ok(true),
        _ => Err(InboundWriteError::Conflict),
    }
}
fn policy(
    db: &Connection,
    owner: &str,
    cid: &str,
    state: &ConversationState,
) -> Result<(bool, bool), InboundWriteError> {
    // Legacy workspace_policy reads revision even when only defaults are used.
    if setting(db, owner, "workspace_policy_revision")?
        .filter(|s| !s.is_empty())
        .is_some_and(|s| s.trim().parse::<i64>().is_err())
    {
        return Err(InboundWriteError::Conflict);
    }
    let bots = default_enabled(db, owner, "telegram_bot")?;
    let action: Option<String> = db
        .query_row(
            "SELECT action FROM main.workspace_chat_rules WHERE user_id=?1 AND conversation_id=?2",
            params![owner, cid],
            |r| r.get(0),
        )
        .optional()?;
    let excluded:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM main.workspace_exclusions WHERE user_id=?1 AND conversation_id=?2)",params![owner,cid],|r|r.get(0))?;
    let allowed = match action.as_deref() {
        Some("allow") => true,
        Some("ignore") => false,
        None | Some("inherit") => default_enabled(db, owner, &state.kind)?,
        _ => return Err(InboundWriteError::Conflict),
    };
    let disabled = setting(db, owner, &format!("ai_disabled_account:{}", state.account))?
        .as_deref()
        == Some("1");
    Ok((bots, allowed && !excluded && !disabled))
}
#[derive(Clone, PartialEq)]
pub(super) struct EventState {
    seq: i64,
    conversation: String,
    eligible: bool,
    reconciled: bool,
    queued_at: f64,
}
pub(super) fn event_state(
    db: &Connection,
    owner: &str,
    source: &str,
    id: &str,
) -> Result<Option<EventState>, InboundWriteError> {
    let row:Option<(i64,String,i64,i64,f64)>=db.query_row("SELECT seq,conversation_id,eligible,reconciled,queued_at FROM main.workspace_events WHERE user_id=?1 COLLATE BINARY AND source=?2 COLLATE BINARY AND message_id=?3 COLLATE BINARY",params![owner,source,id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?;
    let Some((seq, conversation, eligible, reconciled, queued_at)) = row else {
        return Ok(None);
    };
    if seq <= 0
        || !matches!(eligible, 0 | 1)
        || !matches!(reconciled, 0 | 1)
        || !queued_at.is_finite()
    {
        return Err(InboundWriteError::Conflict);
    }
    Ok(Some(EventState {
        seq,
        conversation,
        eligible: eligible == 1,
        reconciled: reconciled == 1,
        queued_at,
    }))
}
pub(super) fn apply_workspace(
    db: &Connection,
    owner: &str,
    account: SelectedIngressAccount<'_>,
    cid: &str,
    row: &CompleteTextIngressRow<'_>,
    inserted: bool,
    state: &ConversationState,
    clock: &mut impl FnMut() -> Result<f64, InboundWriteError>,
) -> Result<Option<EventState>, InboundWriteError> {
    use InboundWriteError::{Conflict, Readback};
    let msg = &row.message;
    let source = account.source();
    let before = event_state(db, owner, source, msg.message_id)?;
    if before
        .as_ref()
        .is_some_and(|event| event.conversation != cid)
        || inserted && before.is_some()
    {
        return Err(Conflict);
    }
    let (bots, allowed) = policy(db, owner, cid, state)?;
    let eligible = !msg.reconciliation && (!msg.sender_is_bot || bots) && allowed;
    let expected = match before {
        None if inserted && msg.direction == "incoming" => {
            let now = clock()?;
            if !now.is_finite() {
                return Err(Conflict);
            }
            if db.execute("INSERT INTO main.workspace_events(user_id,source,message_id,conversation_id,eligible,reconciled,queued_at) VALUES (?1,?2,?3,?4,?5,?6,?7)",params![owner,source,msg.message_id,cid,eligible,msg.reconciliation,now])?!=1{return Err(Conflict)}
            let actual = event_state(db, owner, source, msg.message_id)?.ok_or(Readback)?;
            if actual.conversation != cid
                || actual.eligible != eligible
                || actual.reconciled != msg.reconciliation
                || actual.queued_at != now
            {
                return Err(Readback);
            }
            Some(actual)
        }
        Some(old) => {
            let mut next = old.clone();
            // Existing live listener may promote only prior reconciliation.
            if msg.direction != "incoming" || msg.sender_is_bot && !bots {
                next.eligible = false
            }
            if msg.direction == "incoming" && !msg.reconciliation && old.reconciled {
                next.eligible = eligible;
                next.reconciled = false
            }
            if next!=old && db.execute("UPDATE main.workspace_events SET eligible=?1,reconciled=?2 WHERE user_id=?3 AND source=?4 AND message_id=?5 AND conversation_id=?6 AND seq=?7 AND eligible=?8 AND reconciled=?9 AND queued_at=?10",params![next.eligible,next.reconciled,owner,source,msg.message_id,cid,old.seq,old.eligible,old.reconciled,old.queued_at])?!=1{return Err(Conflict)}
            Some(next)
        }
        None => None,
    };
    if event_state(db, owner, source, msg.message_id)? != expected {
        return Err(Readback);
    }
    Ok(expected)
}
#[derive(Clone, PartialEq)]
pub(super) struct ContactState {
    name: String,
    updated_at: f64,
    explicit: bool,
}
pub(super) fn contact_state(
    db: &Connection,
    owner: &str,
    source: &str,
    sender: &str,
) -> Result<Option<ContactState>, InboundWriteError> {
    let row:Option<(String,f64,i64)>=db.query_row("SELECT name,updated_at,is_explicit FROM main.contact_names WHERE user_id=?1 AND source=?2 AND sender=?3",params![owner,source,sender],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
    match row {
        None => Ok(None),
        Some((name, updated_at, explicit))
            if matches!(explicit, 0 | 1) && updated_at.is_finite() =>
        {
            Ok(Some(ContactState {
                name,
                updated_at,
                explicit: explicit == 1,
            }))
        }
        _ => Err(InboundWriteError::Conflict),
    }
}
pub(super) fn apply_contact(
    db: &Connection,
    owner: &str,
    source: &str,
    sender: &str,
    name: &str,
    now: f64,
    title: bool,
) -> Result<Option<ContactState>, InboundWriteError> {
    let before = contact_state(db, owner, source, sender)?;
    if !name.is_empty()
        && (before
            .as_ref()
            .is_none_or(|v| v.name != name && (title || !v.explicit)))
    {
        let changes = if title {
            db.execute("INSERT OR REPLACE INTO main.contact_names(user_id,source,sender,name,updated_at) VALUES (?1,?2,?3,?4,?5)",params![owner,source,sender,name,now])?
        } else {
            db.execute("INSERT INTO main.contact_names(user_id,source,sender,name,updated_at,is_explicit) VALUES (?1,?2,?3,?4,?5,0) ON CONFLICT(user_id,source,sender) DO UPDATE SET name=excluded.name,updated_at=excluded.updated_at WHERE contact_names.is_explicit=0",params![owner,source,sender,name,now])?
        };
        if changes != 1 {
            return Err(InboundWriteError::Conflict);
        }
        let expected = Some(ContactState {
            name: name.to_owned(),
            updated_at: now,
            explicit: false,
        });
        if contact_state(db, owner, source, sender)? != expected {
            return Err(InboundWriteError::Readback);
        }
        Ok(expected)
    } else {
        Ok(before)
    }
}
pub(super) fn apply_conversation(
    db: &Connection,
    owner: &str,
    cid: &str,
    before: ConversationState,
    sender: &str,
    inserted: bool,
    now: f64,
) -> Result<ConversationState, InboundWriteError> {
    use InboundWriteError::{Conflict, Readback};
    let mut next = before.clone();
    if sender != before.sender {
        if db.execute(
            "UPDATE main.conversations SET sender=?1 WHERE user_id=?2 AND id=?3 AND sender=?4",
            params![sender, owner, cid, before.sender],
        )? != 1
        {
            return Err(Conflict);
        }
        next.sender = sender.to_owned();
    }
    if inserted {
        if db.execute("UPDATE main.conversations SET updated_at=?1 WHERE user_id=?2 AND id=?3 AND updated_at=?4",params![now,owner,cid,before.updated_at])?!=1{return Err(Conflict)}
        next.updated_at = now;
    }
    if conversation_state(db, owner, cid)? != next {
        return Err(Readback);
    }
    Ok(next)
}

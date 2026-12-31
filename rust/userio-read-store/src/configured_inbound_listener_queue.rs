//! Durable event replacing legacy process-local listener dispatch. No auto-reply
//! delivery claim, selected sender or external operation is produced here.
use super::*;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ListenerEvent {
    conversation: String,
    created_at: f64,
}

pub(super) fn initialize_listener_queue(db: &Connection) -> Result<(), InboundWriteError> {
    db.execute_batch(include_str!("inbound_listener_queue_schema.sql"))?;
    Ok(())
}

fn listener_event(
    db: &Connection, owner: &str, account: SelectedIngressAccount<'_>, id: &str,
) -> Result<Option<ListenerEvent>, InboundWriteError> {
    Ok(db.query_row(
        "SELECT conversation_id,created_at FROM main.post_ingress_listener_queue WHERE user_id=?1 COLLATE BINARY AND source=?2 COLLATE BINARY AND account_ref=?3 COLLATE BINARY AND message_id=?4 COLLATE BINARY",
        params![owner,account.source(),account.account_ref(),id],
        |r| Ok(ListenerEvent { conversation:r.get(0)?, created_at:r.get(1)? })
    ).optional()?)
}

pub(super) fn stage_listener_event(
    db: &Connection, owner: &str, account: SelectedIngressAccount<'_>,
    cid: &str, row: &InboundMessageRow<'_>, inserted: bool, now: f64,
) -> Result<Option<ListenerEvent>, InboundWriteError> {
    // All complete selected pages are ordinary nonpassive observations. The
    // old Service.receive condition additionally requires acceptance, direction,
    // reconciliation and account AI exclusion; the SQL observes that preference
    // inside the same transaction. The listener itself owns bot/freshness/send gates.
    let before=listener_event(db,owner,account,row.message_id)?;
    if before.as_ref().is_some_and(|event|event.conversation != cid || !event.created_at.is_finite()) {
        return Err(InboundWriteError::Conflict);
    }
    let changed=db.execute(include_str!("inbound_listener_queue_insert.sql"),
        params![owner,account.source(),account.account_ref(),row.message_id,cid,now,
            inserted,row.direction,row.reconciliation])?;
    let expected=match changed {
        0=>before,
        1 if before.is_none()=>Some(ListenerEvent{conversation:cid.to_owned(),created_at:now}),
        _=>return Err(InboundWriteError::Readback),
    };
    verify_listener_event(db,owner,account,row.message_id,&expected)?;
    Ok(expected)
}

pub(super) fn verify_listener_event(
    db: &Connection, owner: &str, account: SelectedIngressAccount<'_>, id: &str,
    expected: &Option<ListenerEvent>,
) -> Result<(), InboundWriteError> {
    if &listener_event(db,owner,account,id)? != expected {
        return Err(InboundWriteError::Readback);
    }
    Ok(())
}

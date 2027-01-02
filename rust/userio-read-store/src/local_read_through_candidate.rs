//! Candidate-only legacy local mark_read_through metadata and statement source.
//! No read mark, provider receipt, ACK, cursor write or route admission.
use crate::{cursor_reads::ReadCursor, AdmittedOwner};
use std::collections::BTreeSet;

pub(super) const MARK_READ_THROUGH: &str = "UPDATE messages SET seen_at=COALESCE(seen_at,?)
    WHERE user_id=? AND conversation_id=? AND deleted_at IS NULL AND direction!='outgoing'
    AND (received_at<? OR (received_at=? AND rowid<=?))
    AND seen_at IS NULL";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ReadThroughRequest<'a> {
    pub(crate) raw_conversation_id: &'a str,
    pub(crate) message_id: &'a str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FirstAliasObservation<'a> {
    pub(crate) owner: &'a str,
    pub(crate) raw_conversation_id: &'a str,
    pub(crate) resolved_conversation_id: &'a str,
}

#[derive(Debug)]
pub(crate) struct CursorObservation<'a> {
    pub(crate) owner: &'a str,
    pub(crate) selected_message_id: &'a str,
    // Actual resolved conversation from the existing read_cursor query.
    pub(crate) queried_conversation_id: &'a str,
    pub(crate) cursor: Option<&'a ReadCursor>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ReadThroughRow<'a> {
    pub(crate) owner: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) rowid: i64,
    pub(crate) received_at: f64,
    pub(crate) direction: &'a str,
    pub(crate) deleted: bool,
    pub(crate) seen: bool,
    // Exact match to the selected nondeleted cursor key, observed by the
    // retained producer, not an arbitrary message id from this helper.
    pub(crate) cursor_key_matches: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct CompleteReadThroughObservation<'a> {
    pub(crate) owner: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) complete: bool,
    pub(crate) rows: &'a [ReadThroughRow<'a>],
}

#[derive(Debug, PartialEq)]
pub(crate) struct LocalReadThroughCandidate<'a> {
    pub(crate) conversation_id: &'a str,
    pub(crate) cursor_rowid: i64,
    pub(crate) cursor_received_at: f64,
    pub(crate) observed_now: f64,
    // Set of selected rowids, sorted only for deterministic diagnostics; no
    // execution order or successful affected-row count is asserted.
    pub(crate) candidate_rowids: Vec<i64>,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum ReadThroughFactsError {
    MissingObservation,
    MissingCursor,
    IncoherentObservation,
}

/// Exact local read predicate from complete retained same-owner metadata.
/// Legacy resolves the conversation once, then read_cursor resolves again.
/// Do not import a second-hop cursor boundary into a different update chat.
/// No source/provider_read predicate: those are distinct provider effects.
pub(crate) fn propose_local_read_through<'a>(
    owner: &AdmittedOwner<'_>,
    request: ReadThroughRequest<'_>,
    alias: Option<FirstAliasObservation<'a>>,
    cursor: Option<CursorObservation<'_>>,
    snapshot: Option<CompleteReadThroughObservation<'_>>,
    observed_now: f64,
) -> Result<LocalReadThroughCandidate<'a>, ReadThroughFactsError> {
    use ReadThroughFactsError::*;
    let alias = alias.ok_or(MissingObservation)?;
    let observed = cursor.ok_or(MissingObservation)?;
    let snapshot = snapshot.ok_or(MissingObservation)?;
    if request.raw_conversation_id.is_empty()
        || request.message_id.is_empty()
        || alias.owner != owner.user_id()
        || alias.raw_conversation_id != request.raw_conversation_id
        || alias.resolved_conversation_id.is_empty()
        || observed.owner != owner.user_id()
        || observed.selected_message_id != request.message_id
        || observed.queried_conversation_id != alias.resolved_conversation_id
        || snapshot.owner != owner.user_id()
        || snapshot.conversation_id != alias.resolved_conversation_id
        || !snapshot.complete
        || !observed_now.is_finite()
    {
        return Err(IncoherentObservation);
    }
    let cursor = observed.cursor.ok_or(MissingCursor)?;
    if !cursor.received_at.is_finite() {
        return Err(IncoherentObservation);
    }
    let mut keys = BTreeSet::new();
    let mut candidates = BTreeSet::new();
    let mut observed_cursor = false;
    for row in snapshot.rows {
        if row.owner != owner.user_id()
            || row.conversation_id != alias.resolved_conversation_id
            || !row.received_at.is_finite()
            || !keys.insert(row.rowid)
        {
            return Err(IncoherentObservation);
        }
        if row.rowid == cursor.rowid || row.cursor_key_matches {
            if row.rowid != cursor.rowid
                || !row.cursor_key_matches
                || row.deleted
                || row.received_at != cursor.received_at
                || row.direction != cursor.direction
            {
                return Err(IncoherentObservation);
            }
            observed_cursor = true;
        }
        if !row.deleted
            && row.direction != "outgoing"
            && !row.seen
            && (row.received_at < cursor.received_at
                || (row.received_at == cursor.received_at && row.rowid <= cursor.rowid))
        {
            candidates.insert(row.rowid);
        }
    }
    if !observed_cursor {
        return Err(IncoherentObservation);
    }
    Ok(LocalReadThroughCandidate {
        conversation_id: alias.resolved_conversation_id,
        cursor_rowid: cursor.rowid,
        cursor_received_at: cursor.received_at,
        observed_now,
        candidate_rowids: candidates.into_iter().collect(),
    })
}

#[cfg(test)]
#[path = "local_read_through_candidate_tests.rs"]
mod tests;

#[derive(Debug)]
pub(crate) enum ReadThroughEffectError {
    MissingConversation, InvalidCursor, ProviderUnavailable, Changed, Storage(rusqlite::Error),
}
impl From<rusqlite::Error> for ReadThroughEffectError {
    fn from(error:rusqlite::Error)->Self{Self::Storage(error)}
}
#[derive(Clone,PartialEq)]
struct ActualRow {
    rowid:i64, id:String, received_at:f64, direction:String, deleted_at:Option<f64>, seen_at:Option<f64>,provider_read:Option<i64>,
}
fn rows(db:&rusqlite::Connection,owner:&AdmittedOwner<'_>,chat:&str)->Result<Vec<ActualRow>,ReadThroughEffectError>{
    let mut statement=db.prepare("SELECT rowid,message_id,received_at,direction,deleted_at,seen_at,provider_read FROM main.messages WHERE user_id=?1 AND conversation_id=?2 ORDER BY rowid")?;
    let actual=statement.query_map(rusqlite::params![owner.user_id(),chat],|r|Ok(ActualRow{rowid:r.get(0)?,id:r.get(1)?,received_at:r.get(2)?,direction:r.get(3)?,deleted_at:r.get(4)?,seen_at:r.get(5)?,provider_read:r.get(6)?}))?.collect::<rusqlite::Result<Vec<_>>>()?;
    if actual.iter().any(|r|!r.received_at.is_finite()||r.seen_at.is_some_and(|t|!t.is_finite())||r.deleted_at.is_some_and(|t|!t.is_finite())){return Err(ReadThroughEffectError::Changed);}
    Ok(actual)
}
fn auto_read(db:&rusqlite::Connection,owner:&AdmittedOwner<'_>)->Result<bool,ReadThroughEffectError>{
    use rusqlite::OptionalExtension;
    let value:Option<String>=db.query_row("SELECT value FROM main.user_preferences WHERE user_id=?1 AND key='auto_read'",[owner.user_id()],|r|r.get(0)).optional()?;
    Ok(value.as_deref().unwrap_or("true")=="true")
}
pub(crate) struct ReadThroughReceipt {
    requested:String, chat:crate::conversation_identity::ConversationIdentity,rows:Vec<ActualRow>,auto_read:bool,
    changed:usize,stealth:bool,
}
impl ReadThroughReceipt{
    pub(crate) fn verify(&self,db:&rusqlite::Connection,owner:&AdmittedOwner<'_>)->Result<(),ReadThroughEffectError>{
        if crate::conversation_identity::lookup_conversation_identity(db,owner,&self.requested)?.as_ref()!=Some(&self.chat)
            || crate::conversation_identity::lookup_conversation_identity(db,owner,&self.chat.id)?.as_ref()!=Some(&self.chat)
            || auto_read(db,owner)?!=self.auto_read || rows(db,owner,&self.chat.id)?!=self.rows{
            return Err(ReadThroughEffectError::Changed);
        }
        Ok(())
    }
    pub(crate) fn response(&self)->serde_json::Value{
        if self.stealth{serde_json::json!({"changed":0,"skipped":"stealth","provider_acknowledged":false})}
        else{serde_json::json!({"changed":self.changed,"provider_acknowledged":false})}
    }
}
/// Ordinary local read effect only. Existing Telegram acknowledgement
/// must precede any local read update; no acknowledged provider is inferred.
pub(crate) fn stage_local_read_through(tx:&rusqlite::Transaction<'_>,owner:&AdmittedOwner<'_>,request:ReadThroughRequest<'_>,automatic:bool,now:f64)->Result<ReadThroughReceipt,ReadThroughEffectError>{
    use ReadThroughEffectError::*;
    let chat=crate::conversation_identity::lookup_conversation_identity(tx,owner,request.raw_conversation_id)?.ok_or(MissingConversation)?;
    if crate::conversation_identity::lookup_conversation_identity(tx,owner,&chat.id)?.as_ref()!=Some(&chat){return Err(Changed);}
    let mut actual=rows(tx,owner,&chat.id)?;
    let mut matching=actual.iter().filter(|r|r.id==request.message_id&&r.deleted_at.is_none());
    let cursor=matching.next().filter(|r|r.direction!="outgoing").ok_or(InvalidCursor)?;
    if matching.next().is_some(){return Err(Changed);}
    let read_cursor=ReadCursor{rowid:cursor.rowid,received_at:cursor.received_at,direction:cursor.direction.clone()};
    let selected=actual.iter().map(|r|ReadThroughRow{owner:owner.user_id(),conversation_id:&chat.id,rowid:r.rowid,received_at:r.received_at,direction:&r.direction,deleted:r.deleted_at.is_some(),seen:r.seen_at.is_some(),cursor_key_matches:r.id==request.message_id&&r.deleted_at.is_none()}).collect::<Vec<_>>();
    let candidate=propose_local_read_through(owner,request,Some(FirstAliasObservation{owner:owner.user_id(),raw_conversation_id:request.raw_conversation_id,resolved_conversation_id:&chat.id}),
        Some(CursorObservation{owner:owner.user_id(),selected_message_id:request.message_id,queried_conversation_id:&chat.id,cursor:Some(&read_cursor)}),
        Some(CompleteReadThroughObservation{owner:owner.user_id(),conversation_id:&chat.id,complete:true,rows:&selected}),now).map_err(|_|Changed)?;
    let auto=auto_read(tx,owner)?;
    let stealth=automatic&&!auto;
    let changed=if stealth{0}else{
        if chat.source=="telegram"{return Err(ProviderUnavailable);}
        let changed=tx.execute(MARK_READ_THROUGH,rusqlite::params![now,owner.user_id(),chat.id,read_cursor.received_at,read_cursor.received_at,read_cursor.rowid])?;
        if changed!=candidate.candidate_rowids.len(){return Err(Changed);}
        for row in &mut actual{
            if candidate.candidate_rowids.binary_search(&row.rowid).is_ok(){row.seen_at=Some(now);}
        }
        changed
    };
    let receipt=ReadThroughReceipt{requested:request.raw_conversation_id.to_owned(),chat,rows:actual,auto_read:auto,changed,stealth};
    receipt.verify(tx,owner)?;
    Ok(receipt)
}

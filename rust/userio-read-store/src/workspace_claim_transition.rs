//! Actual existing workspace lease renew/complete/fail storage operation.
//! The caller retains the verified owner/read admission, exact operation and
//! selected writable store. The read-only runtime is not a writer; this code
//! neither opens a store nor activates an endpoint or issues a lease.
use crate::{
    owner_read_router::{project_capability_status, validate_preference_schema},
    workspace_chat_policy::ReadCapabilityFact,
    AdmittedOwner,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

#[derive(Debug)]
pub(crate) enum TransitionError {
    ReadDenied,
    InvalidInput,
    ClaimNotFound,
    OwnershipMismatch,
    NotActive,
    Expired,
    UnexpectedReadback,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for TransitionError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

pub(crate) enum Transition<'a> {
    Renew { lease_seconds: u64 },
    Complete { detail: Option<&'a str> },
    Fail { detail: Option<&'a str> },
}

struct Plan {
    action: &'static str,
    status: &'static str,
    expires_at: f64,
    completed_at: Option<f64>,
    detail: Option<String>,
}

fn python_trim(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{001c}'..='\u{001f}'))
}

fn plan(action: Transition<'_>, now: f64) -> Result<Plan, TransitionError> {
    if !now.is_finite() {
        return Err(TransitionError::InvalidInput);
    }
    let detail = |raw: Option<&str>| {
        raw.map(python_trim)
            .filter(|value| !value.is_empty())
            .map(|value| value.chars().take(2000).collect::<String>())
    };
    match action {
        Transition::Renew { lease_seconds } if (30..=3600).contains(&lease_seconds) => {
            let expires_at = now + lease_seconds as f64;
            if !expires_at.is_finite() || expires_at <= now {
                return Err(TransitionError::InvalidInput);
            }
            Ok(Plan {
                action: "renewed",
                status: "claimed",
                expires_at,
                completed_at: None,
                detail: None,
            })
        }
        Transition::Renew { .. } => Err(TransitionError::InvalidInput),
        Transition::Complete { detail: raw } => Ok(Plan {
            action: "completed",
            status: "done",
            expires_at: now,
            completed_at: Some(now),
            detail: detail(raw),
        }),
        Transition::Fail { detail: raw } => Ok(Plan {
            action: "failed",
            status: "failed",
            expires_at: now,
            completed_at: Some(now),
            detail: detail(raw),
        }),
    }
}

#[derive(PartialEq)]
struct Row {
    owner: String,
    worker: String,
    token_hash: String,
    status: String,
    expires_at: f64,
    attempts: i64,
    claimed_at: f64,
    updated_at: f64,
    completed_at: Option<f64>,
    last_error: Option<String>,
}

fn selected(tx: &Transaction<'_>, owner: &str, event: i64) -> Result<Option<Row>, TransitionError> {
    let row = tx.query_row(
        "SELECT user_id,worker_id,lease_token_hash,status,lease_expires_at,attempts,claimed_at,updated_at,completed_at,last_error
         FROM main.workspace_claims WHERE user_id=?1 COLLATE BINARY AND event_seq=?2",
        params![owner,event],
        |r| Ok(Row {owner:r.get(0)?,worker:r.get(1)?,token_hash:r.get(2)?,status:r.get(3)?,
            expires_at:r.get(4)?,attempts:r.get(5)?,claimed_at:r.get(6)?,updated_at:r.get(7)?,
            completed_at:r.get(8)?,last_error:r.get(9)?}),
    ).optional()?;
    if row.as_ref().is_some_and(|r| {
        r.owner != owner
            || ![r.expires_at, r.claimed_at, r.updated_at]
                .into_iter()
                .all(f64::is_finite)
            || r.completed_at.is_some_and(|v| !v.is_finite())
    }) {
        return Err(TransitionError::UnexpectedReadback);
    }
    Ok(row)
}

fn still_read_enabled(tx: &Transaction<'_>, owner: &str) -> Result<(), TransitionError> {
    validate_preference_schema(tx).map_err(|_| TransitionError::ReadDenied)?;
    let value: Option<String> = tx.query_row(
        "SELECT value FROM main.user_preferences WHERE user_id=?1 COLLATE BINARY AND key='capability:read' COLLATE BINARY",
        [owner], |r|r.get(0)
    ).optional()?;
    if !project_capability_status(value.as_deref()) {
        return Err(TransitionError::ReadDenied);
    }
    Ok(())
}

/// The lease token is validated only against its existing digest and never
/// returned or changed. Both fixed mutations and observation use one immediate
/// transaction; if the expected update or exact append is absent, roll back.
pub(crate) fn stage_transition(
    tx:&Transaction<'_>,reader:Option<&Connection>,
    owner: &AdmittedOwner<'_>,
    read: ReadCapabilityFact,
    event_seq: i64,
    worker: &str,
    lease_token: &str,
    action: Transition<'_>,
    now: f64,
) -> Result<StagedTransition, TransitionError> {
    use TransitionError::*;
    if read != ReadCapabilityFact::Enabled || tx.is_autocommit() || reader.is_some_and(|db|!db.is_autocommit()) {
        return Err(ReadDenied);
    }
    let worker = python_trim(worker);
    if event_seq <= 0
        || worker.is_empty()
        || worker.chars().count() > 128
        || !lease_token.starts_with("ucl_")
    {
        return Err(InvalidInput);
    }
    let plan = plan(action, now)?;
    let owner = owner.user_id();
    if let Some(db)=reader {if !db.is_readonly("main")? {return Err(ReadDenied);}}
    still_read_enabled(tx, owner)?;
    let old = selected(tx, owner, event_seq)?.ok_or(ClaimNotFound)?;
    let expected_hash = format!("{:x}", Sha256::digest(lease_token.as_bytes()));
    if old.worker != worker
        || !bool::from(old.token_hash.as_bytes().ct_eq(expected_hash.as_bytes()))
    {
        return Err(OwnershipMismatch);
    }
    if old.status != "claimed" {
        return Err(NotActive);
    }
    if old.expires_at <= now {
        return Err(Expired);
    }
    let last_error = if plan.action == "failed" {
        plan.detail.as_deref()
    } else {
        None
    };
    if tx.execute(
        include_str!("workspace_claim_transition_update.sql"),
        params![
            plan.status,
            plan.expires_at,
            now,
            plan.completed_at,
            last_error,
            owner,
            event_seq,
            old.worker, old.token_hash, old.status, old.expires_at, old.attempts,
            old.claimed_at, old.updated_at, old.completed_at, old.last_error
        ],
    )? != 1
    {
        return Err(UnexpectedReadback);
    }
    if tx.execute(
        include_str!("workspace_claim_transition_log.sql"),
        params![
            owner,
            event_seq,
            worker,
            plan.action,
            now,
            plan.detail.as_deref()
        ],
    )? != 1
    {
        return Err(UnexpectedReadback);
    }
    let log_id = tx.last_insert_rowid();
    let observed = selected(tx, owner, event_seq)?.ok_or(UnexpectedReadback)?;
    if observed.worker != worker
        || !bool::from(
            observed
                .token_hash
                .as_bytes()
                .ct_eq(expected_hash.as_bytes()),
        )
        || observed.status != plan.status
        || observed.expires_at != plan.expires_at
        || observed.attempts != old.attempts
        || observed.claimed_at != old.claimed_at
        || observed.updated_at != now
        || observed.completed_at != plan.completed_at
        || observed.last_error.as_deref() != last_error
    {
        return Err(UnexpectedReadback);
    }
    let observed_log: Option<(String, i64, String, String, f64, Option<String>)> = tx
        .query_row(
            "SELECT user_id,event_seq,worker_id,action,at,detail FROM main.workspace_claim_log
         WHERE id=?1 AND user_id=?2 COLLATE BINARY AND event_seq=?3",
            params![log_id, owner, event_seq],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()?;
    if observed_log.as_ref()
        != Some(&(
            owner.to_owned(),
            event_seq,
            worker.to_owned(),
            plan.action.to_owned(),
            now,
            plan.detail.clone(),
        ))
    {
        return Err(UnexpectedReadback);
    }
    let log=observed_log.ok_or(UnexpectedReadback)?;
    Ok(StagedTransition{
        writer:&**tx as *const Connection as usize,reader:reader.map(|db|db as *const Connection as usize),
        owner:owner.to_owned(),event_seq,row:observed,log_id,log,
        response:json!({"ok":true,"claim":{"event_seq":event_seq,"worker_id":worker,
        "status":plan.status,"lease_expires_at":plan.expires_at,"attempts":old.attempts,
        "completed_at":plan.completed_at,"detail":plan.detail}})
    })
}


pub(crate) struct StagedTransition {
    writer:usize,reader:Option<usize>,owner:String,event_seq:i64,row:Row,log_id:i64,
    log:(String,i64,String,String,f64,Option<String>),response:Value,
}
impl StagedTransition {
    fn verify(&self,db:&Connection,owner:&AdmittedOwner<'_>)->Result<(),TransitionError>{
        use TransitionError::UnexpectedReadback;
        if owner.user_id()!=self.owner{return Err(UnexpectedReadback);}
        let snapshot=db.unchecked_transaction()?;
        still_read_enabled(&snapshot,owner.user_id())?;
        if selected(&snapshot,owner.user_id(),self.event_seq)?.as_ref()!=Some(&self.row){return Err(UnexpectedReadback);}
        let log:Option<(String,i64,String,String,f64,Option<String>)>=snapshot.query_row(
            "SELECT user_id,event_seq,worker_id,action,at,detail FROM main.workspace_claim_log WHERE id=?1 AND user_id=?2 COLLATE BINARY AND event_seq=?3",
            params![self.log_id,self.owner,self.event_seq],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).optional()?;
        if log.as_ref()!=Some(&self.log){return Err(UnexpectedReadback);}
        snapshot.commit()?;
        Ok(())
    }
    pub(crate) fn verify_transition_committed(self,writer:&Connection,reader:&Connection,owner:&AdmittedOwner<'_>)->Result<Value,TransitionError>{
        use TransitionError::UnexpectedReadback;
        if !writer.is_autocommit()||!reader.is_autocommit()||writer as *const Connection as usize!=self.writer||
            self.reader!=Some(reader as *const Connection as usize){return Err(UnexpectedReadback);}
        self.verify(writer,owner)?;
        self.verify(reader,owner)?;
        Ok(self.response)
    }
}

/// Existing isolated store caller retains the original signature. The raw
/// primary route uses stage_transition within its already admitted transaction.
pub(crate) fn transition(
    connection:&mut Connection,owner:&AdmittedOwner<'_>,read:ReadCapabilityFact,
    event_seq:i64,worker:&str,lease_token:&str,action:Transition<'_>,now:f64,
)->Result<Value,TransitionError>{
    let tx=connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let staged=stage_transition(&tx,None,owner,read,event_seq,worker,lease_token,action,now)?;
    tx.commit()?;
    staged.verify(connection,owner)?;
    Ok(staged.response)
}

#[cfg(test)]
#[path = "workspace_claim_transition_tests.rs"]
mod tests;

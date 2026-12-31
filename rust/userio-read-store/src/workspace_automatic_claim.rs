//! Automatic workspace claim producer on the same admitted retained writer
//! transaction. Never expose a lease before its actual commit/readback.
use crate::{
    owner_read_router::{project_capability_status,validate_preference_schema},
    secretary_schema_migration::workspace_secretary_base_schema::validate_workspace,
    workspace_chat_policy::ReadCapabilityFact,AdmittedOwner,ReadStore,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD,Engine};
use ring::rand::{SecureRandom,SystemRandom};
use rusqlite::{params,Connection,OptionalExtension,Transaction};
use sha2::{Digest,Sha256};
use super::automatic_claim_context::{stage_claim_context,verify_claim_context};
use serde_json::Value;

#[derive(Debug)]
pub(crate) enum AutomaticClaimError {
    InvalidInput,ReadDenied,Preflight,Readback,Context,Entropy,Storage(rusqlite::Error),
}
impl From<rusqlite::Error> for AutomaticClaimError {
    fn from(error:rusqlite::Error)->Self{Self::Storage(error)}
}
#[derive(Clone,Debug)]
struct Candidate{seq:i64,conversation:String,queued_at:f64,status:Option<String>,expiry:Option<f64>}
struct Lease {
    seq:i64,worker:String,token:String,hash:String,expires:f64,attempts:i64,
    now:f64,action:&'static str,previous:Option<String>,log_id:i64,
}
pub(crate) struct StagedAutomaticClaim {
    writer:usize,reader:usize,user:String,retired:Vec<i64>,batch:Vec<i64>,leader:Option<i64>,
    coalesced:Vec<i64>,now:f64,lease:Option<Lease>,context:Option<Value>,
}
pub(crate) struct DurableAutomaticClaim {
    pub(crate) event_seq:i64,
    pub(crate) worker_id:String,
    pub(crate) lease_token:String,
    pub(crate) expires_at:f64,
    pub(crate) attempts:i64,
    pub(crate) event:Value,
}

fn read_enabled(tx:&Transaction<'_>,owner:&AdmittedOwner<'_>,read:ReadCapabilityFact)->Result<(),AutomaticClaimError>{
    if read!=ReadCapabilityFact::Enabled||tx.is_autocommit(){return Err(AutomaticClaimError::ReadDenied);}
    validate_preference_schema(tx).map_err(|_|AutomaticClaimError::ReadDenied)?;
    let value:Option<String>=tx.query_row("SELECT value FROM main.user_preferences WHERE user_id=?1 COLLATE BINARY AND key='capability:read' COLLATE BINARY",[owner.user_id()],|r|r.get(0)).optional()?;
    if !project_capability_status(value.as_deref()){return Err(AutomaticClaimError::ReadDenied);}
    Ok(())
}
fn needed(tx:&Transaction<'_>,owner:&AdmittedOwner<'_>,read:ReadCapabilityFact,seq:i64)->Result<bool,AutomaticClaimError>{
    ReadStore::automatic_preflight_in_admitted_transaction(owner,seq,read,tx)
        .map_err(|_|AutomaticClaimError::Preflight)?
        .get("needed").and_then(|v|v.as_bool()).ok_or(AutomaticClaimError::Preflight)
}
fn candidates(tx:&Transaction<'_>,owner:&str,after:i64,direct_only:bool,now:f64)->Result<Vec<Candidate>,AutomaticClaimError>{
    let mut statement=tx.prepare(include_str!("workspace_automatic_pending.sql"))?;
    let rows=statement.query_map(params![owner,after,direct_only,now],|r|Ok(Candidate{
        seq:r.get(0)?,conversation:r.get(1)?,queued_at:r.get(2)?,status:r.get(3)?,expiry:r.get(4)?
    }))?.collect::<Result<Vec<_>,_>>()?;
    if rows.iter().any(|r|r.seq<=after||!r.queued_at.is_finite()||r.expiry.is_some_and(|x|!x.is_finite())){
        return Err(AutomaticClaimError::Readback);
    }
    Ok(rows)
}
fn batch_members(db:&Connection,user:&str,leader:i64)->Result<Vec<i64>,AutomaticClaimError>{
    let mut statement=db.prepare("SELECT event_seq FROM main.workspace_batches WHERE user_id=?1 COLLATE BINARY AND leader_seq=?2 ORDER BY event_seq")?;
    let rows=statement.query_map(params![user,leader],|r|r.get(0))?.collect::<Result<Vec<_>,_>>()?;
    Ok(rows)
}
fn prepare_batch(tx:&Transaction<'_>,owner:&AdmittedOwner<'_>,read:ReadCapabilityFact,after:i64,direct_only:bool,now:f64,evidence:&mut StagedAutomaticClaim)->Result<Option<Candidate>,AutomaticClaimError>{
    let user=owner.user_id();
    let paused:Option<String>=tx.query_row("SELECT value FROM main.user_preferences WHERE user_id=?1 COLLATE BINARY AND key='automatic_ai_paused' COLLATE BINARY",[user],|r|r.get(0)).optional()?;
    if paused.as_deref()==Some("1"){return Ok(None);}
    let mut pending=Vec::new();
    for row in candidates(tx,user,after,direct_only,now)? {
        if !needed(tx,owner,read,row.seq)? {
            if tx.execute("UPDATE main.workspace_events SET eligible=0 WHERE user_id=?1 COLLATE BINARY AND seq=?2 AND eligible=1",params![user,row.seq])?!=1{return Err(AutomaticClaimError::Readback);}
            evidence.retired.push(row.seq);
        }else{pending.push(row);}
    }
    let Some(first)=pending.iter().find(|r|r.queued_at<=now-300.) else{return Ok(None)};
    let existing=batch_members(tx,user,first.seq)?;
    if !existing.is_empty()||first.status.is_some(){
        evidence.leader=Some(first.seq);evidence.batch=existing;
        return Ok(Some(first.clone()));
    }
    // A fixed five minute window from oldest ready arrival. Newer messages in
    // this conversation join the batch; they do not postpone the first.
    let batch:Vec<_>=pending.iter().filter(|r|r.conversation==first.conversation&&r.status.is_none()).take(100).collect();
    let Some(leader)=batch.last().map(|r|(**r).clone()) else{return Ok(Some(first.clone()))};
    evidence.leader=Some(leader.seq);
    for member in batch {
        tx.execute(include_str!("workspace_automatic_member.sql"),params![user,leader.seq,member.seq])?;
        evidence.batch.push(member.seq);
        if member.seq!=leader.seq {
            let detail=format!("coalesced into event {}",leader.seq);
            if tx.execute(include_str!("workspace_automatic_coalesce.sql"),params![user,member.seq,now,detail])?!=1{return Err(AutomaticClaimError::Readback);}
            evidence.coalesced.push(member.seq);
        }
    }
    if batch_members(tx,user,leader.seq)?!=evidence.batch{return Err(AutomaticClaimError::Readback);}
    Ok(Some(leader))
}
fn token()->Result<(String,String),AutomaticClaimError>{
    let mut bytes=[0u8;32];
    SystemRandom::new().fill(&mut bytes).map_err(|_|AutomaticClaimError::Entropy)?;
    let token=format!("ucl_{}",URL_SAFE_NO_PAD.encode(bytes));
    let hash=format!("{:x}",Sha256::digest(token.as_bytes()));
    Ok((token,hash))
}
fn acquire(tx:&Transaction<'_>,owner:&str,row:&Candidate,worker:&str,lease_seconds:u64,now:f64)->Result<Lease,AutomaticClaimError>{
    // Exact ordinary claim selection, rechecked after automatic coalescing.
    let previous:Option<(Option<String>,Option<f64>,i64)>=tx.query_row(
        "SELECT wc.status,wc.lease_expires_at,COALESCE(wc.attempts,0)
        FROM main.workspace_events e
        JOIN main.messages m ON m.user_id=e.user_id AND m.source=e.source AND m.message_id=e.message_id
        JOIN main.conversations c ON c.user_id=e.user_id AND c.id=e.conversation_id
        LEFT JOIN main.workspace_claims wc ON wc.user_id=e.user_id AND wc.event_seq=e.seq
        LEFT JOIN main.workspace_chat_rules wr ON wr.user_id=e.user_id AND wr.conversation_id=e.conversation_id
        LEFT JOIN main.workspace_policy_defaults wd ON wd.user_id=e.user_id AND wd.conversation_kind=c.conversation_kind
        WHERE e.user_id=?1 COLLATE BINARY AND e.seq=?2 AND m.direction='incoming' AND e.eligible=1
        AND NOT EXISTS(SELECT 1 FROM main.workspace_exclusions wx WHERE wx.user_id=e.user_id AND wx.conversation_id=e.conversation_id)
        AND (wr.action='allow' OR (wr.action IS NULL AND COALESCE(wd.enabled,CASE WHEN c.conversation_kind='direct' THEN 1 ELSE 0 END)=1))
        AND (wc.event_seq IS NULL OR wc.status='failed' OR (wc.status='claimed' AND wc.lease_expires_at<=?3))",
        params![owner,row.seq,now],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))
    ).optional()?;
    let Some((status,expiry,prior))=previous else{return Err(AutomaticClaimError::Readback)};
    if status!=row.status||expiry!=row.expiry||prior<0{return Err(AutomaticClaimError::Readback);}
    let attempts=prior.checked_add(1).ok_or(AutomaticClaimError::Readback)?;
    let expires=now+lease_seconds as f64;
    let (token,hash)=token()?;
    if tx.execute(include_str!("workspace_claim_acquire.sql"),params![owner,row.seq,worker,hash,expires,attempts,now,status,expiry])?!=1{return Err(AutomaticClaimError::Readback);}
    let action=if status.is_none(){"claimed"}else{"reclaimed"};
    if tx.execute(include_str!("workspace_claim_transition_log.sql"),params![owner,row.seq,worker,action,now,status])?!=1{return Err(AutomaticClaimError::Readback);}
    Ok(Lease{seq:row.seq,worker:worker.into(),token,hash,expires,attempts,now,action,previous:status,log_id:tx.last_insert_rowid()})
}
pub(crate) fn stage_automatic_claim(tx:&Transaction<'_>,reader:&Connection,owner:&AdmittedOwner<'_>,read:ReadCapabilityFact,worker:&str,lease_seconds:u64,after:i64,direct_only:bool,now:f64)->Result<StagedAutomaticClaim,AutomaticClaimError>{
    let worker=worker.trim_matches(|ch:char|ch.is_whitespace()||matches!(ch,'\u{001c}'..='\u{001f}'));
    if worker.is_empty()||worker.chars().count()>128||!(30..=3600).contains(&lease_seconds)||after<0||!now.is_finite()||!(now+lease_seconds as f64>now){return Err(AutomaticClaimError::InvalidInput);}
    if !reader.is_autocommit()||!reader.is_readonly("main")?{return Err(AutomaticClaimError::ReadDenied);}
    read_enabled(tx,owner,read)?;
    validate_workspace(tx).map_err(|_|AutomaticClaimError::Preflight)?;
    let mut staged=StagedAutomaticClaim{writer:&**tx as *const Connection as usize,reader:reader as *const Connection as usize,user:owner.user_id().into(),retired:vec![],batch:vec![],leader:None,coalesced:vec![],now,lease:None,context:None};
    if let Some(selected)=prepare_batch(tx,owner,read,after,direct_only,now,&mut staged)? {
        staged.lease=Some(acquire(tx,owner.user_id(),&selected,worker,lease_seconds,now)?);
        staged.context=Some(stage_claim_context(tx,owner,read,selected.seq,now).map_err(|_|AutomaticClaimError::Context)?);
    }
    staged.recheck(tx,owner.user_id())?;
    Ok(staged)
}
impl StagedAutomaticClaim {
    pub(crate) fn event_seq(&self)->Option<i64>{self.lease.as_ref().map(|r|r.seq)}
    pub(crate) fn recheck(&self,db:&Connection,user:&str)->Result<(),AutomaticClaimError>{
        if self.user!=user{return Err(AutomaticClaimError::Readback);}
        for seq in &self.retired {
            if db.query_row("SELECT eligible FROM main.workspace_events WHERE user_id=?1 COLLATE BINARY AND seq=?2",params![user,seq],|r|r.get::<_,i64>(0))?!=0{return Err(AutomaticClaimError::Readback);}
        }
        if let Some(leader)=self.leader{
            if batch_members(db,user,leader)?!=self.batch{return Err(AutomaticClaimError::Readback);}
            for seq in &self.coalesced {
                let found:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM main.workspace_claims WHERE user_id=?1 COLLATE BINARY AND event_seq=?2 AND worker_id='batch' AND lease_token_hash='' AND status='completed' AND lease_expires_at=?3 AND attempts=0 AND claimed_at=?3 AND updated_at=?3 AND completed_at=?3 AND last_error=?4)",params![user,seq,self.now,format!("coalesced into event {leader}")],|r|r.get(0))?;
                if !found{return Err(AutomaticClaimError::Readback);}
            }
        }
        if let Some(lease)=&self.lease {
            let found:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM main.workspace_claims WHERE user_id=?1 COLLATE BINARY AND event_seq=?2 AND worker_id=?3 COLLATE BINARY AND lease_token_hash=?4 COLLATE BINARY AND status='claimed' AND lease_expires_at=?5 AND attempts=?6 AND claimed_at=?7 AND updated_at=?7 AND completed_at IS NULL AND last_error IS NULL)",params![user,lease.seq,lease.worker,lease.hash,lease.expires,lease.attempts,lease.now],|r|r.get(0))?;
            let log:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM main.workspace_claim_log WHERE id=?1 AND user_id=?2 COLLATE BINARY AND event_seq=?3 AND worker_id=?4 COLLATE BINARY AND action=?5 COLLATE BINARY AND at=?6 AND detail IS ?7)",params![lease.log_id,user,lease.seq,lease.worker,lease.action,lease.now,lease.previous],|r|r.get(0))?;
            if !found||!log{return Err(AutomaticClaimError::Readback);}
        }
        Ok(())
    }
    pub(crate) fn verify_committed(self,writer:&Connection,reader:&Connection,owner:&AdmittedOwner<'_>)->Result<Option<DurableAutomaticClaim>,AutomaticClaimError>{
        if !writer.is_autocommit()||!reader.is_autocommit()||writer as *const Connection as usize!=self.writer||reader as *const Connection as usize!=self.reader{return Err(AutomaticClaimError::Readback);}
        for connection in [writer,reader] {
            let snapshot=connection.unchecked_transaction()?;
            read_enabled(&snapshot,owner,ReadCapabilityFact::Enabled)?;
            self.recheck(&snapshot,owner.user_id())?;
            if let (Some(lease),Some(context))=(&self.lease,&self.context){
                verify_claim_context(&snapshot,owner,ReadCapabilityFact::Enabled,lease.seq,context)
                    .map_err(|_|AutomaticClaimError::Context)?;
            }
            snapshot.commit()?;
        }
        match (self.lease,self.context){
            (Some(lease),Some(event))=>Ok(Some(DurableAutomaticClaim{event_seq:lease.seq,worker_id:lease.worker,lease_token:lease.token,expires_at:lease.expires,attempts:lease.attempts,event})),
            (None,None)=>Ok(None),
            _=>Err(AutomaticClaimError::Context),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_batch_oldest_arrival_and_secure_claim_rollback() {
        let mut db=Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../tests/fixtures/workspace_chat_policy.sql")).unwrap();
        db.execute_batch("CREATE TABLE IF NOT EXISTS workspace_claims(user_id TEXT,event_seq INTEGER,worker_id TEXT,lease_token_hash TEXT,status TEXT,lease_expires_at REAL,attempts INTEGER,claimed_at REAL,updated_at REAL,completed_at REAL,last_error TEXT,PRIMARY KEY(user_id,event_seq));CREATE TABLE IF NOT EXISTS workspace_claim_log(id INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT,event_seq INTEGER,worker_id TEXT,action TEXT,at REAL,detail TEXT);CREATE TABLE workspace_batches(user_id TEXT,leader_seq INTEGER,event_seq INTEGER,PRIMARY KEY(user_id,event_seq));CREATE TABLE workspace_events(seq INTEGER PRIMARY KEY,user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,eligible INTEGER,reconciled INTEGER,queued_at REAL);CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,body TEXT,direction TEXT,received_at REAL,sender_is_bot INTEGER,deleted_at REAL,seen_at REAL,provider_read INTEGER,PRIMARY KEY(user_id,source,message_id));INSERT INTO conversations VALUES('owner','c','max','max:10','20','sender','direct',1),('other','c','max','max:10','20','sender','direct',1);INSERT INTO workspace_events VALUES(1,'owner','max','a','c',1,0,1),(2,'owner','max','b','c',1,0,350),(3,'owner','max','bot','c',1,0,2),(4,'other','max','a','c',1,0,1);INSERT INTO messages VALUES('owner','max','a','c','body','incoming',1,0,NULL,NULL,NULL),('owner','max','b','c','body','incoming',2,0,NULL,NULL,NULL),('owner','max','bot','c','body','incoming',3,1,NULL,NULL,NULL),('other','max','a','c','body','incoming',1,0,NULL,NULL,NULL)").unwrap();
        let owner=AdmittedOwner::from_admission("owner").unwrap();
        let tx=db.transaction().unwrap();
        let mut evidence=StagedAutomaticClaim{writer:&*tx as *const Connection as usize,reader:0,user:"owner".into(),retired:vec![],batch:vec![],leader:None,coalesced:vec![],now:400.,lease:None,context:None};
        let picked=prepare_batch(&tx,&owner,ReadCapabilityFact::Enabled,0,false,400.,&mut evidence).unwrap().unwrap();
        assert_eq!(picked.seq,2);
        assert_eq!(evidence.retired,vec![3]);assert_eq!(evidence.batch,vec![1,2]);assert_eq!(evidence.coalesced,vec![1]);
        let lease=acquire(&tx,"owner",&picked,"worker",600,400.).unwrap();
        assert!(lease.token.starts_with("ucl_"));assert_eq!(lease.token.len(),47);assert_eq!(lease.hash,format!("{:x}",Sha256::digest(lease.token.as_bytes())));
        assert!(acquire(&tx,"owner",&picked,"other",600,401.).is_err());
        evidence.lease=Some(lease);
        evidence.recheck(&tx,"owner").unwrap();
        tx.rollback().unwrap();
        assert_eq!(db.query_row("SELECT COUNT(*) FROM workspace_claims",[],|r|r.get::<_,i64>(0)).unwrap(),0);
        assert_eq!(db.query_row("SELECT eligible FROM workspace_events WHERE seq=3",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    }
}

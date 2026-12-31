//! Actual selected secretary deep queue operation. Only an existing
//! completed/review triage or immutable failed parent can enter here; no
//! classifier, summary generation, worker progress or provider effect.
use super::{decode_row,project_row,valid_job_id,overview::secretary_overview};
use crate::{AdmittedOwner,ReadStore,workspace_chat_policy::ReadCapabilityFact,
    owner_messages_after_metadata::resolve_owner_alias_snapshot};
use rusqlite::{params,Connection,OptionalExtension,Transaction};
use ring::rand::{SecureRandom,SystemRandom};
use serde_json::{json,Value};

#[derive(Debug)]
pub(crate) enum DeepError{Invalid(&'static str),Missing(&'static str),Forbidden(&'static str),ModelUnavailable,Unavailable,Storage(rusqlite::Error)}
impl From<rusqlite::Error> for DeepError{fn from(e:rusqlite::Error)->Self{Self::Storage(e)}}
fn uuid()->Result<String,DeepError>{
    let mut bytes=[0u8;16];SystemRandom::new().fill(&mut bytes).map_err(|_|DeepError::Unavailable)?;
    bytes[6]=(bytes[6]&15)|64;bytes[8]=(bytes[8]&63)|128;
    let mut id=String::from("secretary-");
    for byte in bytes{use std::fmt::Write;write!(&mut id,"{byte:02x}").map_err(|_|DeepError::Unavailable)?;}
    Ok(id)
}
fn job_by_id(db:&Connection,user:&str,id:&str)->Result<Option<Value>,DeepError>{
    let row=db.query_row(include_str!("secretary_store_get.sql"),params![user,id],decode_row).optional()?;
    row.map(project_row).transpose().map_err(|_|DeepError::Unavailable)
}
fn selected_job(db:&Connection,user:&str,chat:&str,seq:i64,parent:Option<&str>)->Result<Value,DeepError>{
    let id:String=if let Some(parent)=parent{
        db.query_row("SELECT job_id FROM main.conversation_secretary_jobs WHERE user_id=?1 COLLATE BINARY AND parent_job_id=?2 COLLATE BINARY",
            params![user,parent],|r|r.get(0))?
    }else{
        db.query_row("SELECT job_id FROM main.conversation_secretary_jobs WHERE user_id=?1 COLLATE BINARY AND conversation_id=?2 COLLATE BINARY AND event_seq=?3 AND parent_job_id IS NULL",
            params![user,chat,seq],|r|r.get(0))?
    };
    job_by_id(db,user,&id)?.ok_or(DeepError::Unavailable)
}
type Marker=(String,String,Option<String>,Option<f64>,f64);
fn marker(db:&Connection,user:&str,seq:i64)->Result<Marker,DeepError>{
    db.query_row("SELECT request_id,status,deep_actor,deep_requested_at,updated_at FROM main.workspace_triage
        WHERE user_id=?1 COLLATE BINARY AND event_seq=?2",params![user,seq],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?
        .ok_or(DeepError::Invalid("completed triage not found"))
}
fn str_field<'a>(v:&'a Value,k:&str)->Result<&'a str,DeepError>{v[k].as_str().ok_or(DeepError::Unavailable)}
fn int_field(v:&Value,k:&str)->Result<i64,DeepError>{v[k].as_i64().ok_or(DeepError::Unavailable)}
fn valid_request(s:&str)->bool{!s.is_empty()&&s.len()<=128&&s.bytes().all(|b|b.is_ascii_alphanumeric()||b"_.:-".contains(&b))}
pub(crate) struct StagedDeep {
    user:String,chat:String,seq:i64,parent:Option<String>,parent_evidence:Option<Value>,job:Value,mark:Marker,
    writer:usize,reader:usize,body:Value,
}
impl StagedDeep {
    fn verify(&self,db:&Connection)->Result<(),DeepError>{
        if marker(db,&self.user,self.seq)?!=self.mark ||
            selected_job(db,&self.user,&self.chat,self.seq,self.parent.as_deref())?!=self.job{
            return Err(DeepError::Unavailable);
        }
        if let Some(parent)=&self.parent{
            if job_by_id(db,&self.user,parent)?!=self.parent_evidence{return Err(DeepError::Unavailable);}
        }
        Ok(())
    }
    pub(crate) fn verify_committed(self,writer:&Connection,reader:&Connection,owner:&AdmittedOwner<'_>)->Result<Value,DeepError>{
        if owner.user_id()!=self.user || self.writer!=writer as *const Connection as usize ||
            self.reader!=reader as *const Connection as usize || !writer.is_autocommit()||!reader.is_autocommit(){
            return Err(DeepError::Unavailable);
        }
        let w=writer.unchecked_transaction()?;self.verify(&w)?;w.commit()?;
        let r=reader.unchecked_transaction()?;self.verify(&r)?;r.commit()?;
        Ok(self.body)
    }
}
pub(crate) fn stage_secretary_deep(tx:&Transaction<'_>,reader:&Connection,owner:&AdmittedOwner<'_>,
    raw_chat:&str,retry:&str,actor:&str,now:f64)->Result<StagedDeep,DeepError>{
    if tx.is_autocommit()||!now.is_finite()||actor.trim().is_empty()||actor.trim().chars().count()>128{return Err(DeepError::Unavailable);}
    let actor=actor.trim();
    let user=owner.user_id();
    let chat=resolve_owner_alias_snapshot(tx,owner,raw_chat).map_err(|_|DeepError::Unavailable)?;
    let parent=if retry.is_empty(){None}else{
        if !valid_job_id(retry){return Err(DeepError::Invalid("invalid secretary job id"));}
        let parent=job_by_id(tx,user,retry)?.ok_or(DeepError::Missing("secretary job not found"))?;
        // Service-level retry compares the actual requested ID before alias resolution.
        if str_field(&parent,"conversation_id")?!=raw_chat{return Err(DeepError::Invalid("secretary retry conversation mismatch"));}
        if str_field(&parent,"status")?!="failed"{return Err(DeepError::Invalid("only a failed secretary job can be retried"));}
        Some(parent)
    };
    let mut before=secretary_overview(tx,owner,raw_chat).map_err(|e|match e{
        super::overview::OverviewError::NotFound=>DeepError::Missing("conversation not found"),
        _=>DeepError::Unavailable,
    })?;
    let (seq,request,source,account,peer,message,attempt)=if let Some(parent)=&parent{
        (int_field(parent,"event_seq")?,str_field(parent,"triage_request_id")?.to_owned(),str_field(parent,"source")?.to_owned(),
        str_field(parent,"account_ref")?.to_owned(),str_field(parent,"peer_id")?.to_owned(),str_field(parent,"message_id")?.to_owned(),
        int_field(parent,"attempt")?.checked_add(1).ok_or(DeepError::Unavailable)?)
    }else{
        let selected=&before["conversation"];let triage=&before["triage"];
        let seq=selected["event_seq"].as_i64().ok_or(DeepError::Invalid("conversation has no incoming message to analyse"))?;
        let status=triage["status"].as_str().unwrap_or("");
        if triage["event_seq"].as_i64()!=Some(seq) || !matches!(status,"completed"|"review") ||
            (status=="review"&&triage.get("last_error").is_some()) ||
            (status=="completed"&&before["summary"].as_str().unwrap_or("").is_empty()){
            return Err(DeepError::ModelUnavailable);
        }
        (seq,str_field(triage,"request_id")?.to_owned(),str_field(selected,"source")?.to_owned(),
            str_field(selected,"account_ref")?.to_owned(),str_field(selected,"peer_id")?.to_owned(),
            str_field(selected,"message_id")?.to_owned(),1)
    };
    if seq<=0||attempt<1||!valid_request(&request){return Err(DeepError::Unavailable);}
    // Preserve actual current eligible event and exact source/message/chat.
    // Retry keeps its immutable parent identity even when a newer event exists.
    let event:Option<(String,String,String,i64,String,Option<f64>,String)>=tx.query_row(
        "SELECT e.conversation_id,e.source,e.message_id,e.eligible,m.direction,m.deleted_at,m.conversation_id
         FROM main.workspace_events e JOIN main.messages m ON m.user_id=e.user_id AND m.source=e.source AND m.message_id=e.message_id
         WHERE e.user_id=?1 COLLATE BINARY AND e.seq=?2",params![user,seq],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?))).optional()?;
    let Some((event_chat,event_source,event_msg,eligible,direction,deleted,message_chat))=event else{return Err(DeepError::Missing("workspace event not found"));};
    if event_chat!=chat||message_chat!=chat||event_source!=source||event_msg!=message{
        return Err(DeepError::Invalid("conversation event mismatch"));
    }
    let policy=ReadStore::workspace_policy_for_conversation_id_in_snapshot(owner,&chat,ReadCapabilityFact::Enabled,tx)
        .map_err(|_|DeepError::Unavailable)?;
    if policy["allowed"]!=true||eligible==0||direction!="incoming"||deleted.is_some(){
        return Err(DeepError::Forbidden("workspace policy no longer allows this chat"));
    }
    let old=marker(tx,user,seq)?;
    if old.0!=request||!matches!(old.1.as_str(),"completed"|"review"){return Err(DeepError::Invalid("completed triage not found"));}
    if tx.execute("UPDATE main.workspace_triage SET deep_actor=?1,deep_requested_at=COALESCE(deep_requested_at,?2),updated_at=?2
        WHERE user_id=?3 COLLATE BINARY AND event_seq=?4 AND request_id=?5 COLLATE BINARY AND status=?6
          AND deep_actor IS ?7 AND deep_requested_at IS ?8 AND updated_at=?9",
        params![actor,now,user,seq,request,old.1,old.2,old.3,old.4])?!=1{return Err(DeepError::Unavailable);}
    let mark=(request.clone(),old.1,Some(actor.to_owned()),Some(old.3.unwrap_or(now)),now);
    if marker(tx,user,seq)?!=mark{return Err(DeepError::Unavailable);}
    let parent_id=parent.as_ref().map(|_|retry);
    tx.execute("INSERT OR IGNORE INTO main.conversation_secretary_jobs
        (user_id,job_id,conversation_id,event_seq,triage_request_id,actor,source,account_ref,peer_id,message_id,parent_job_id,attempt,status,created_at,updated_at)
        VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,'accepted',?13,?13)",
        params![user,uuid()?,chat,seq,request,actor,source,account,peer,message,parent_id,attempt,now])?;
    let job=selected_job(tx,user,&chat,seq,parent_id)?;
    if str_field(&job,"conversation_id")?!=chat||int_field(&job,"event_seq")?!=seq||str_field(&job,"triage_request_id")?!=request||
        str_field(&job,"source")?!=source||str_field(&job,"account_ref")?!=account||str_field(&job,"peer_id")?!=peer||
        str_field(&job,"message_id")?!=message||int_field(&job,"attempt")?!=attempt||job["parent_job_id"].as_str()!=parent_id{
        return Err(DeepError::Unavailable);
    }
    before["deep"]=job.clone();before["ok"]=json!(true);
    if parent.is_none(){before["actor"]=json!(actor);}
    let staged=StagedDeep{user:user.to_owned(),chat,seq,parent:parent_id.map(str::to_owned),parent_evidence:parent,
        job,mark,writer:&**tx as *const Connection as usize,reader:reader as *const Connection as usize,body:before};
    staged.verify(tx)?;
    Ok(staged)
}


#[cfg(test)]
mod tests{
    use super::*;
    use std::{fs,path::PathBuf,sync::atomic::{AtomicU64,Ordering}};
    struct Fixture(PathBuf);impl Drop for Fixture{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
    #[test]
    fn actual_cached_deep_job_replay_retry_and_policy_refusal(){
        static N:AtomicU64=AtomicU64::new(0);
        let fixture=Fixture(std::env::temp_dir().join(format!("userio-secretary-deep-{}-{}",std::process::id(),N.fetch_add(1,Ordering::Relaxed))));
        fs::create_dir(&fixture.0).unwrap();
        let path=fixture.0.join("fixture.sqlite3");
        let mut writer=Connection::open(&path).unwrap();
        writer.execute_batch(include_str!("../tests/fixtures/workspace_chat_policy.sql")).unwrap();
        writer.execute_batch(r#"CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,body TEXT,received_at REAL,direction TEXT,deleted_at REAL);
          CREATE TABLE workspace_events(seq INTEGER PRIMARY KEY,user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,eligible INTEGER,reconciled INTEGER);
          CREATE TABLE workspace_triage(user_id TEXT,event_seq INTEGER,request_id TEXT,status TEXT,attempts INTEGER,send_state TEXT,result_json TEXT,draft_ids_json TEXT,last_error TEXT,selected_draft_id TEXT,send_receipt TEXT,feedback_label TEXT,feedback_actor TEXT,feedback_at REAL,deep_actor TEXT,deep_requested_at REAL,updated_at REAL,PRIMARY KEY(user_id,event_seq));
          CREATE TABLE conversation_secretary_jobs(user_id TEXT,job_id TEXT,conversation_id TEXT,event_seq INTEGER,triage_request_id TEXT,actor TEXT,source TEXT,account_ref TEXT,peer_id TEXT,message_id TEXT,attempt INTEGER,status TEXT,created_at REAL,updated_at REAL,parent_job_id TEXT,session_id TEXT,session_url TEXT,result_text TEXT,last_error TEXT,worker_id TEXT,PRIMARY KEY(user_id,job_id));
          CREATE UNIQUE INDEX uq_root ON conversation_secretary_jobs(user_id,conversation_id,event_seq) WHERE parent_job_id IS NULL;
          CREATE UNIQUE INDEX uq_parent ON conversation_secretary_jobs(user_id,parent_job_id) WHERE parent_job_id IS NOT NULL;
          CREATE TABLE conversation_summaries(user_id TEXT,conversation_id TEXT,summary TEXT,through_message_rowid INTEGER,through_message_id TEXT,summarized_message_count INTEGER,updated_at REAL);
          CREATE TABLE drafts(user_id TEXT,id TEXT,body TEXT,status TEXT,outbox_receipt TEXT);
          INSERT INTO conversations VALUES('owner','chat','telegram','account','peer','sender','direct',2),('foreign','chat','telegram','foreign-account','foreign-peer','foreign','direct',99);
          INSERT INTO workspace_chat_rules VALUES('owner','chat','allow','explicit fixture');
          INSERT INTO user_preferences VALUES('owner','summary_retention_days','0',0);
          INSERT INTO messages VALUES('owner','telegram','m','chat','incoming',1,'incoming',NULL);
          INSERT INTO workspace_events VALUES(1,'owner','telegram','m','chat',1,0);
          INSERT INTO workspace_triage(user_id,event_seq,request_id,status,attempts,send_state,result_json,draft_ids_json,updated_at) VALUES('owner',1,'req','completed',1,'none','{"importance":0.84}','[]',1);
          INSERT INTO conversation_summaries VALUES('owner','chat','Cached summary',1,'m',1,1);"#).unwrap();
        let reader=Connection::open_with_flags(&path,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let owner=AdmittedOwner::from_admission("owner").unwrap();
        let run=|writer:&mut Connection,retry:&str,now:f64|{
            let tx=writer.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).unwrap();
            let staged=stage_secretary_deep(&tx,&reader,&owner,"chat",retry,"userio-web:owner",now)?;
            tx.commit()?;staged.verify_committed(writer,&reader,&owner)
        };
        let first=run(&mut writer,"",2.).unwrap();
        assert_eq!(first["deep"]["status"],"accepted");
        let id=first["deep"]["job_id"].as_str().unwrap();
        let replay=run(&mut writer,"",3.).unwrap();assert_eq!(replay["deep"]["job_id"],id);
        assert!(matches!(run(&mut writer,id,4.),Err(DeepError::Invalid("only a failed secretary job can be retried"))));
        writer.execute("UPDATE conversation_secretary_jobs SET status='failed',last_error='old error' WHERE job_id=?1",[id]).unwrap();
        let retry=run(&mut writer,id,5.).unwrap();assert_eq!(retry["deep"]["parent_job_id"],id);assert_eq!(retry["deep"]["attempt"],2);
        let duplicate=run(&mut writer,id,6.).unwrap();assert_eq!(duplicate["deep"]["job_id"],retry["deep"]["job_id"]);
        assert_eq!(job_by_id(&reader,"owner",id).unwrap().unwrap()["error"],"old error");
        writer.execute("UPDATE workspace_chat_rules SET action='ignore' WHERE user_id='owner' AND conversation_id='chat'",[]).unwrap();
        let mark=marker(&reader,"owner",1).unwrap();
        assert!(matches!(run(&mut writer,id,7.),Err(DeepError::Forbidden(_))));
        assert_eq!(marker(&reader,"owner",1).unwrap(),mark);
        writer.execute("UPDATE workspace_chat_rules SET action='allow' WHERE user_id='owner' AND conversation_id='chat'",[]).unwrap();
        writer.execute("DELETE FROM conversation_summaries WHERE user_id='owner'",[]).unwrap();
        assert!(matches!(run(&mut writer,"",8.),Err(DeepError::ModelUnavailable)));
        assert_eq!(marker(&reader,"owner",1).unwrap(),mark);
    }
}

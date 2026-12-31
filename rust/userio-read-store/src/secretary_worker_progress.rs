//! Actual external secretary worker's progress receipt. No model or worker
//! launch, no lookup outside this retained owner/job; the configured service
//! caller supplies the real worker's observations using the legacy contract.
use super::{decode_row,project_row,valid_job_id};
use crate::AdmittedOwner;
use rusqlite::{params,Connection,OptionalExtension,Transaction};
use serde_json::{json,Value};

#[derive(Debug)]
pub(crate) enum ProgressError{Invalid(&'static str),Missing,Unavailable,Storage(rusqlite::Error)}
impl From<rusqlite::Error> for ProgressError{fn from(e:rusqlite::Error)->Self{Self::Storage(e)}}
fn trim(s:&str)->&str{s.trim_matches(|c:char|c.is_whitespace()||matches!(c,'\u{001c}'..='\u{001f}'))}
fn text(body:&Value,key:&str)->Result<String,ProgressError>{
    match body.get(key){
        None|Some(Value::Null)|Some(Value::Bool(false))=>Ok(String::new()),
        Some(Value::Bool(true))=>Ok("True".into()),
        Some(Value::Number(n)) if n.as_f64()==Some(0.)=>Ok(String::new()),
        Some(Value::Number(n))=>Ok(n.to_string()),
        Some(Value::String(s))=>Ok(s.clone()),
        _=>Err(ProgressError::Invalid("invalid secretary job progress")),
    }
}
// urlsplit-compatible fixed origin/no query/path and exactly one encoded
// fragment segment. Count percent triplets as one grammar atom, not bytes.
fn session_url(raw:&str)->Result<String,ProgressError>{
    let s=trim(raw);if s.is_empty(){return Ok(String::new());}
    let invalid=ProgressError::Invalid("invalid Agent Herder session URL");
    if s.chars().count()>1024||s.chars().any(|c|(c as u32)<=32){return Err(invalid);}
    let Some((scheme,tail))=s.split_once("://") else{return Err(invalid)};
    if !scheme.eq_ignore_ascii_case("https"){return Err(invalid);}
    let Some((origin,fragment))=tail.split_once('#') else{return Err(invalid)};
    if !matches!(origin,"agent.bezrabotnyi.com"|"agent.bezrabotnyi.com/"|"agent.bezrabotnyi.com?"|"agent.bezrabotnyi.com/?"){return Err(invalid);}
    let Some(key)=fragment.strip_prefix("/session/") else{return Err(invalid)};
    let bytes=key.as_bytes();let mut i=0;let mut count=0;
    while i<bytes.len(){
        if bytes[i].is_ascii_alphanumeric()||b"._~-".contains(&bytes[i]){i+=1;}
        else if bytes[i]==b'%'&&i+2<bytes.len()&&bytes[i+1].is_ascii_hexdigit()&&bytes[i+2].is_ascii_hexdigit(){i+=3;}
        else{return Err(invalid);}
        count+=1;
    }
    if !(1..=768).contains(&count){return Err(invalid);}
    Ok(s.to_owned())
}
#[derive(Debug,PartialEq,Clone)]
struct RawProgress{status:String,worker:Option<String>,session:Option<String>,url:Option<String>,result:Option<String>,error:Option<String>,updated:f64}
fn raw(db:&Connection,user:&str,id:&str)->Result<RawProgress,ProgressError>{
    db.query_row("SELECT status,worker_id,session_id,session_url,result_text,last_error,updated_at
        FROM main.conversation_secretary_jobs WHERE user_id=?1 COLLATE BINARY AND job_id=?2 COLLATE BINARY",params![user,id],
        |r|Ok(RawProgress{status:r.get(0)?,worker:r.get(1)?,session:r.get(2)?,url:r.get(3)?,result:r.get(4)?,error:r.get(5)?,updated:r.get(6)?}))
        .optional()?.ok_or(ProgressError::Missing)
}
fn job(db:&Connection,user:&str,id:&str)->Result<Value,ProgressError>{
    let row=db.query_row(include_str!("secretary_store_get.sql"),params![user,id],decode_row).optional()?.ok_or(ProgressError::Missing)?;
    project_row(row).map_err(|_|ProgressError::Unavailable)
}
fn previous(v:&Option<String>)->&str{v.as_deref().unwrap_or("")}
fn immutable(old:&str,new:&str,reason:&'static str)->Result<String,ProgressError>{
    if !old.is_empty()&&!new.is_empty()&&old!=new{return Err(ProgressError::Invalid(reason));}
    Ok(if old.is_empty(){new}else{old}.to_owned())
}
struct Input{phase:String,worker:String,session:String,url:String,result:String,error:String}
fn parse_input(body:&Value)->Result<Input,ProgressError>{
    use ProgressError::Invalid;
    if !body.is_object(){return Err(Invalid("invalid secretary job progress"));}
    let phase=text(body,"phase")?;
    if !matches!(phase.as_str(),"accepted"|"running"|"completed"|"failed"){return Err(Invalid("unsupported secretary job phase"));}
    let worker=text(body,"worker_id")?;let worker=trim(&worker);
    if worker.is_empty()||worker.chars().count()>128{return Err(Invalid("worker_id must be 1-128 characters"));}
    let session=text(body,"session_id")?;let session=trim(&session);
    if session.chars().count()>512||session.chars().any(|c|(c as u32)<32){return Err(Invalid("invalid Agent Herder session id"));}
    let url=session_url(&text(body,"session_url")?)?;
    let result=text(body,"result")?;let result=trim(&result);
    let error=text(body,"error")?;let error=trim(&error);
    if result.chars().count()>20_000||error.chars().count()>2_000{return Err(Invalid("secretary job result is too large"));}
    Ok(Input{phase,worker:worker.to_owned(),session:session.to_owned(),url,result:result.to_owned(),error:error.to_owned()})
}
fn projection(old:&RawProgress,input:Input,now:f64)->Result<RawProgress,ProgressError>{
    use ProgressError::Invalid;
    let Input{phase,worker,session,url,result,error}=input;
    let worker=worker.as_str();let session=session.as_str();let result=result.as_str();let error=error.as_str();
    let allowed=match old.status.as_str(){
        "accepted"=>true,"running"=>phase!="accepted",
        "completed"=>phase=="completed","failed"=>phase=="failed",_=>return Err(ProgressError::Unavailable),
    };
    if !allowed{return Err(Invalid("secretary job phase regression"));}
    if previous(&old.worker).is_empty()&&phase!="accepted"{return Err(Invalid("secretary job must be claimed before progress"));}
    let final_worker=immutable(previous(&old.worker),worker,"secretary job worker binding is immutable")?;
    let final_session=immutable(previous(&old.session),session,"Agent Herder session binding is immutable")?;
    let final_url=immutable(previous(&old.url),&url,"Agent Herder session URL is immutable")?;
    let final_result=immutable(previous(&old.result),result,"secretary job result is immutable")?;
    let final_error=immutable(previous(&old.error),error,"secretary job error is immutable")?;
    match phase.as_str(){
        "accepted"=>if !session.is_empty()||!url.is_empty()||!result.is_empty()||!error.is_empty(){return Err(Invalid("secretary job claim accepts only worker_id"));},
        "running"=>{
            if session.is_empty()||url.is_empty(){return Err(Invalid("running secretary job requires session_id and session_url"));}
            if !result.is_empty()||!error.is_empty(){return Err(Invalid("running secretary job cannot include a terminal result"));}
        }
        "completed"=>{
            if previous(&old.session).is_empty()||previous(&old.url).is_empty(){return Err(Invalid("completed secretary job requires an earlier running session"));}
            if final_result.is_empty()||!error.is_empty(){return Err(Invalid("completed secretary job requires a result only"));}
        }
        "failed"=>{
            if final_error.is_empty()||!result.is_empty(){return Err(Invalid("failed secretary job requires an error only"));}
            if session.is_empty()!=url.is_empty(){return Err(Invalid("failed secretary job session binding must include id and URL"));}
        }
        _=>return Err(ProgressError::Unavailable),
    }
    if !now.is_finite()||!old.updated.is_finite(){return Err(ProgressError::Unavailable);}
    Ok(RawProgress{status:phase,worker:Some(final_worker),session:Some(final_session),url:Some(final_url),
        result:Some(final_result),error:Some(final_error),updated:now})
}

pub(crate) struct StagedProgress{user:String,id:String,expected:RawProgress,projected:Value,writer:usize,reader:usize}
impl StagedProgress{
    fn verify(&self,db:&Connection)->Result<(),ProgressError>{
        if raw(db,&self.user,&self.id)?!=self.expected||job(db,&self.user,&self.id)?!=self.projected{return Err(ProgressError::Unavailable);}
        Ok(())
    }
    pub(crate) fn verify_committed(self,writer:&Connection,reader:&Connection,owner:&AdmittedOwner<'_>)->Result<Value,ProgressError>{
        if owner.user_id()!=self.user||!writer.is_autocommit()||!reader.is_autocommit()||
            self.writer!=writer as *const Connection as usize||self.reader!=reader as *const Connection as usize{return Err(ProgressError::Unavailable);}
        let w=writer.unchecked_transaction()?;self.verify(&w)?;w.commit()?;
        let r=reader.unchecked_transaction()?;self.verify(&r)?;r.commit()?;
        Ok(json!({"ok":true,"job":self.projected}))
    }
}
pub(crate) fn stage_progress(tx:&Transaction<'_>,reader:&Connection,owner:&AdmittedOwner<'_>,id:&str,body:&Value,now:f64)->Result<StagedProgress,ProgressError>{
    if tx.is_autocommit(){return Err(ProgressError::Unavailable);}
    if !valid_job_id(id){return Err(ProgressError::Invalid("invalid secretary job id"));}
    let user=owner.user_id();
    // Validate independent syntax before row lookup, retaining legacy error order.
    let input=parse_input(body)?;
    let old=raw(tx,user,id)?;let mut projected=job(tx,user,id)?;
    let next=projection(&old,input,now)?;
    if tx.execute("UPDATE main.conversation_secretary_jobs SET status=?1,worker_id=?2,session_id=?3,session_url=?4,result_text=?5,last_error=?6,updated_at=?7
        WHERE user_id=?8 COLLATE BINARY AND job_id=?9 COLLATE BINARY AND status=?10 AND worker_id IS ?11 AND session_id IS ?12
          AND session_url IS ?13 AND result_text IS ?14 AND last_error IS ?15 AND updated_at=?16",
        params![next.status,next.worker,next.session,next.url,next.result,next.error,next.updated,user,id,
            old.status,old.worker,old.session,old.url,old.result,old.error,old.updated])?!=1{return Err(ProgressError::Unavailable);}
    projected["status"]=json!(next.status);projected["updated_at"]=json!(next.updated);
    for (key,value) in [("worker_id",&next.worker),("session_id",&next.session),("session_url",&next.url),("result",&next.result),("error",&next.error)]{
        if previous(value).is_empty(){projected.as_object_mut().ok_or(ProgressError::Unavailable)?.remove(key);}
        else{projected[key]=json!(previous(value));}
    }
    let staged=StagedProgress{user:user.to_owned(),id:id.to_owned(),expected:next,projected,
        writer:&**tx as *const Connection as usize,reader:reader as *const Connection as usize};
    staged.verify(tx)?;
    Ok(staged)
}
#[cfg(test)]
#[path="secretary_worker_progress_tests.rs"]
mod tests;

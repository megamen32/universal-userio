//! Actual explicit owner secretary triage only for the legacy cached
//! completed/review result. No new classifier/summary generation or draft.
use super::overview::{secretary_overview,OverviewError};
use crate::{AdmittedOwner,ordinary_base_order_observation::postbase::summary_maintenance_effect::{
    stage_selected_summary_maintenance_receipt,SelectedSummaryReceipt}};
use rusqlite::{params,Connection,Transaction};
use serde_json::{json,Value};

#[derive(Debug)]
pub(crate) enum CachedTriageError{Missing,NoIncoming,ModelUnavailable,Unavailable,Storage(rusqlite::Error)}
impl From<rusqlite::Error> for CachedTriageError{fn from(e:rusqlite::Error)->Self{Self::Storage(e)}}
/// Exact legacy begin_workspace_triage reuse branch. A missing current
/// classification, failed review or missing completed cache needs the actual
/// model/summary producer and is not an accepted native result.
pub(super) fn cached_triage_request(overview:&Value)->Result<(i64,&str),CachedTriageError>{
    let seq=overview["conversation"]["event_seq"].as_i64().ok_or(CachedTriageError::NoIncoming)?;
    let triage=&overview["triage"];
    let status=triage["status"].as_str().unwrap_or("");
    if triage["event_seq"].as_i64()!=Some(seq)||!matches!(status,"completed"|"review")||
        (status=="review"&&triage.get("last_error").is_some())||
        (status=="completed"&&overview["summary"].as_str().unwrap_or("").is_empty()){
        return Err(CachedTriageError::ModelUnavailable);
    }
    let request=triage["request_id"].as_str().filter(|s|!s.is_empty()&&s.len()<=128&&s.bytes().all(|b|b.is_ascii_alphanumeric()||b"_.:-".contains(&b)))
        .ok_or(CachedTriageError::Unavailable)?;
    if seq<=0{return Err(CachedTriageError::Unavailable);}
    Ok((seq,request))
}
fn overview(tx:&Transaction<'_>,owner:&AdmittedOwner<'_>,id:&str)->Result<Value,CachedTriageError>{
    secretary_overview(tx,owner,id).map_err(|e|match e{
        OverviewError::NotFound=>CachedTriageError::Missing,_=>CachedTriageError::Unavailable,
    })
}
fn verify_request(tx:&Transaction<'_>,owner:&AdmittedOwner<'_>,selected:&Value)->Result<(),CachedTriageError>{
    let(seq,request)=cached_triage_request(selected)?;
    let mut statement=tx.prepare("SELECT event_seq FROM main.workspace_triage WHERE user_id=?1 COLLATE BINARY AND request_id=?2 COLLATE BINARY LIMIT 2")?;
    let rows=statement.query_map(params![owner.user_id(),request],|r|r.get::<_,i64>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    if rows.as_slice()!=&[seq]{return Err(CachedTriageError::Unavailable);}
    Ok(())
}
pub(crate) struct StagedCachedTriage{owner:String,id:String,expected:Value,summary:SelectedSummaryReceipt,actor:String,writer:usize,reader:usize}
impl StagedCachedTriage{
    fn verify(&self,tx:&Transaction<'_>,owner:&AdmittedOwner<'_>)->Result<(),CachedTriageError>{
        if self.owner!=owner.user_id()||overview(tx,owner,&self.id)?!=self.expected{return Err(CachedTriageError::Unavailable);}
        verify_request(tx,owner,&self.expected)?;
        self.summary.verify_snapshot(tx,owner).map_err(|_|CachedTriageError::Unavailable)
    }
    pub(crate) fn verify_committed(self,writer:&Connection,reader:&Connection,owner:&AdmittedOwner<'_>)->Result<Value,CachedTriageError>{
        if !writer.is_autocommit()||!reader.is_autocommit()||self.writer!=writer as *const Connection as usize||
            self.reader!=reader as *const Connection as usize{return Err(CachedTriageError::Unavailable);}
        let w=writer.unchecked_transaction()?;self.verify(&w,owner)?;w.commit()?;
        let r=reader.unchecked_transaction()?;self.verify(&r,owner)?;r.commit()?;
        let mut result=self.expected;result["actor"]=json!(self.actor);result["ok"]=json!(true);
        Ok(result)
    }
}
pub(crate) fn stage_cached_triage(tx:&Transaction<'_>,reader:&Connection,owner:&AdmittedOwner<'_>,id:&str,actor:&str,now:f64)
    ->Result<StagedCachedTriage,CachedTriageError>{
    if tx.is_autocommit()||!now.is_finite(){return Err(CachedTriageError::Unavailable);}
    // The existing cached path only has owner summary maintenance; it does
    // not expire drafts or update classification/delivery/job records.
    let first=overview(tx,owner,id)?;
    verify_request(tx,owner,&first)?;
    let summary=stage_selected_summary_maintenance_receipt(tx,owner,now).map_err(|_|CachedTriageError::Unavailable)?;
    let expected=overview(tx,owner,id)?;
    verify_request(tx,owner,&expected)?;
    if expected!=first{return Err(CachedTriageError::Unavailable);}
    let staged=StagedCachedTriage{owner:owner.user_id().to_owned(),id:id.to_owned(),expected,summary,
        actor:actor.chars().take(128).collect(),writer:&**tx as *const Connection as usize,reader:reader as *const Connection as usize};
    staged.verify(tx,owner)?;
    Ok(staged)
}
#[cfg(test)]
#[path="secretary_cached_triage_tests.rs"]
mod tests;

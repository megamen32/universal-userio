//! Actual owner-facing conversation secretary GET. Caller has already
//! retained the authenticated owner/read snapshot; all joined values use its
//! exact owner and canonical conversation. No model or worker side effect.
use super::{decode_row,project_row,latest_event_metadata::{read_event_snapshot,SecretaryEventMetadataError}};
use crate::{AdmittedOwner,owner_messages_after_metadata::resolve_store_anchor_snapshot,
    ordinary_base_order_observation::postbase::summary_maintenance_effect::projected_selected_summary};
use rusqlite::{params,Connection,OptionalExtension,Transaction};
use serde_json::{json,Value};
use std::time::{SystemTime,UNIX_EPOCH};

#[derive(Debug)]
pub(crate) enum OverviewError{NotFound,DraftNotFound,Unavailable,Storage(rusqlite::Error)}
impl From<rusqlite::Error> for OverviewError{fn from(e:rusqlite::Error)->Self{Self::Storage(e)}}

fn triage(db:&Connection,owner:&str,chat:&str)->Result<Value,OverviewError>{
    let row=db.query_row(
        "SELECT wt.event_seq,wt.request_id,wt.status,wt.attempts,wt.send_state,wt.result_json,
                wt.draft_ids_json,wt.last_error,wt.selected_draft_id,wt.send_receipt,
                wt.feedback_label,wt.feedback_actor,wt.feedback_at
         FROM main.workspace_triage wt JOIN main.workspace_events we
            ON we.user_id=wt.user_id AND we.seq=wt.event_seq
         WHERE wt.user_id=?1 COLLATE BINARY AND we.conversation_id=?2 COLLATE BINARY
         ORDER BY wt.event_seq DESC LIMIT 1",params![owner,chat],|r|{
        Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,i64>(3)?,r.get::<_,String>(4)?,
            r.get::<_,Option<String>>(5)?,r.get::<_,Option<String>>(6)?,r.get::<_,Option<String>>(7)?,
            r.get::<_,Option<String>>(8)?,r.get::<_,Option<String>>(9)?,r.get::<_,Option<String>>(10)?,
            r.get::<_,Option<String>>(11)?,r.get::<_,Option<f64>>(12)?))
    }).optional()?;
    let Some((seq,request,status,attempts,send_state,result,ids,error,selected,receipt,feedback,actor,at))=row else{return Ok(Value::Null)};
    let mut result_value=json!({"event_seq":seq,"request_id":request,"status":status,"attempts":attempts,
        "retryable":status=="pending","send_state":send_state,"drafts":[]});
    if let Some(raw)=result.filter(|v|!v.is_empty()){
        result_value["triage"]=serde_json::from_str(&raw).map_err(|_|OverviewError::Unavailable)?;
    }
    let raw=ids.filter(|v|!v.is_empty()).unwrap_or_else(||"[]".into());
    let draft_ids:Vec<String>=serde_json::from_str(&raw).map_err(|_|OverviewError::Unavailable)?;
    let mut drafts=Vec::new();
    for id in draft_ids{
        let row:Option<(String,String,String,Option<String>)>=db.query_row(
            "SELECT id,body,status,outbox_receipt FROM main.drafts WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY",
            params![owner,id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)),
        ).optional()?;
        let Some((id,body,status,receipt))=row else{return Err(OverviewError::DraftNotFound)};
        let mut item=json!({"id":id,"body":body,"status":status});
        if let Some(value)=receipt.filter(|v|!v.is_empty()){item["receipt"]=json!(value);}
        drafts.push(item);
    }
    result_value["drafts"]=json!(drafts);
    for (name,value) in [("last_error",error),("selected_draft_id",selected),("receipt",receipt)]{
        if let Some(value)=value.filter(|v|!v.is_empty()){result_value[name]=json!(value);}
    }
    if let Some(label)=feedback.filter(|v|!v.is_empty()){
        let at=at.filter(|v|v.is_finite()).ok_or(OverviewError::Unavailable)?;
        result_value["feedback"]=json!({"label":label,"actor":actor.unwrap_or_default(),"at":at});
    }
    Ok(result_value)
}
fn deep(db:&Connection,owner:&str,chat:&str)->Result<Value,OverviewError>{
    let row=db.query_row(
        "SELECT job_id,conversation_id,event_seq,triage_request_id,actor,source,account_ref,peer_id,message_id,
                attempt,status,created_at,updated_at,parent_job_id,session_id,session_url,result_text,last_error,worker_id
         FROM main.conversation_secretary_jobs WHERE user_id=?1 COLLATE BINARY AND conversation_id=?2 COLLATE BINARY
         ORDER BY created_at DESC,event_seq DESC,attempt DESC LIMIT 1",params![owner,chat],decode_row,
    ).optional()?;
    match row{Some(row)=>project_row(row).map_err(|_|OverviewError::Unavailable),None=>Ok(Value::Null)}
}
fn replies(db:&Connection,owner:&AdmittedOwner<'_>,chat:&str,message:&str)->Result<Value,OverviewError>{
    // Legacy owner_messages_after omits source in its anchor lookup. A
    // duplicate ambiguous ID has no anchor instead of crossing providers.
    let Some(anchor)=resolve_store_anchor_snapshot(db,owner,chat,message,"",None)
        .map_err(|_|OverviewError::Unavailable)? else{return Ok(json!([]))};
    let mut statement=db.prepare(
        "SELECT message_id,body,received_at,direction FROM main.messages
         WHERE user_id=?1 COLLATE BINARY AND conversation_id=?2 COLLATE BINARY
           AND direction='outgoing' AND deleted_at IS NULL
           AND (received_at,rowid)>(SELECT received_at,rowid FROM main.messages WHERE user_id=?1 COLLATE BINARY AND rowid=?3)
         ORDER BY received_at DESC,rowid DESC LIMIT 5")?;
    let rows=statement.query_map(params![owner.user_id(),chat,anchor],|r|{
        Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,f64>(2)?,r.get::<_,String>(3)?))
    })?.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut out=Vec::new();
    for (message_id,body,received_at,direction) in rows.into_iter().rev(){
        if !received_at.is_finite(){return Err(OverviewError::Unavailable);}
        let body:String=body.chars().take(2000).collect();
        out.push(json!({"message_id":message_id,"body":body,"received_at":received_at,"direction":direction}));
    }
    Ok(json!(out))
}
pub(crate) fn secretary_overview(
    snapshot:&Transaction<'_>,owner:&AdmittedOwner<'_>,id:&str,
)->Result<Value,OverviewError>{
    let selected=read_event_snapshot(snapshot,owner,id).map_err(|e|match e{
        SecretaryEventMetadataError::ConversationNotFound=>OverviewError::NotFound,
        _=>OverviewError::Unavailable,
    })?;
    let chat=&selected.id;
    let mut conversation=json!({"id":chat,"source":selected.source,"account_ref":selected.account_ref,
        "peer_id":selected.peer_id,"conversation_kind":selected.conversation_kind});
    let (triage,summary,deep,replies)=if let Some(event)=selected.event{
        conversation["event_seq"]=json!(event.event_seq);
        conversation["message_id"]=json!(event.message_id);
        conversation["message_source"]=json!(event.message_source);
        conversation["received_at"]=json!(event.received_at);
        let now=SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_|OverviewError::Unavailable)?.as_secs_f64();
        let summary=projected_selected_summary(snapshot,owner,chat,&selected.source,&selected.conversation_kind,
            &event.message_id,&event.message_source,now).map_err(|_|OverviewError::Unavailable)?;
        (triage(snapshot,owner.user_id(),chat)?,summary,deep(snapshot,owner.user_id(),chat)?,
            replies(snapshot,owner,chat,&event.message_id)?)
    }else{(Value::Null,String::new(),Value::Null,json!([]))};
    Ok(json!({"conversation":conversation,"triage":triage,"summary":summary,"deep":deep,
        "owner_messages_after_current":replies}))
}

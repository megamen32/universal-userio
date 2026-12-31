//! Actual existing owner secretary deep POST on selected retained writer.
use super::{raw_http_head::PendingPrimaryMcp,workspace_claim::{clock,read_credential,same_writer_credential},NativeReadReply};
use crate::{auth_startup_config::SelectedAuthStartup,owner_read_router::{decoded_conversation_id,observed_direct_capabilities},
    secretary_store_read::deep_mutation::{stage_secretary_deep,DeepError},AdmittedOwner,ReadStore};
use rusqlite::{Connection,TransactionBehavior};
use serde_json::{json,Value};

fn reply(status:u16,error:&str)->NativeReadReply{NativeReadReply{status,body:json!({"error":error})}}
fn unavailable()->NativeReadReply{reply(503,"secretary writer unavailable")}
fn effect_error(error:DeepError)->NativeReadReply{match error{
    DeepError::Invalid(reason)=>reply(400,reason),
    DeepError::Missing("secretary job not found")=>reply(400,"'secretary job not found'"),
    DeepError::Missing("conversation not found")=>reply(400,"'conversation not found'"),
    DeepError::Missing("workspace event not found")=>reply(400,"'workspace event not found'"),
    DeepError::Missing(reason)=>reply(400,reason),DeepError::Forbidden(reason)=>reply(409,reason),
    DeepError::ModelUnavailable=>reply(503,"secretary triage model or summary refresh unavailable"),
    _=>unavailable(),
}}
fn serve(pending:PendingPrimaryMcp<'_>,store:&ReadStore,writer:&mut Connection,policy:&SelectedAuthStartup)->Result<NativeReadReply,NativeReadReply>{
    let path=pending.head().raw_target().to_owned();
    if pending.head().method()!="POST"||!path.starts_with("/v1/conversations/")||!path.ends_with("/secretary/deep"){return Err(reply(404,"not found"));}
    let chat=decoded_conversation_id(&path,"/secretary/deep").ok_or_else(unavailable)?;
    let owned:Vec<_>=pending.head().header_pairs().map(|(k,v)|(k.to_owned(),v.to_owned())).collect();
    let headers:Vec<_>=owned.iter().map(|(k,v)|(k.as_str(),v.as_str())).collect();
    let inbound=policy.empty_inbound_registration_witness().ok_or_else(unavailable)?;
    if !inbound.proves_no_inbound_match_for(policy){return Err(unavailable());}
    let origin=format!("http://{}",headers.iter().find(|(k,_)|k.eq_ignore_ascii_case("host")).map(|(_,v)|*v).unwrap_or(""));
    if headers.iter().any(|(k,v)|k.eq_ignore_ascii_case("origin")&&!v.is_empty()&&*v!=origin){return Err(reply(403,"forbidden"));}
    if !store.connection.is_readonly("main").map_err(|_|unavailable())?||!writer.is_autocommit(){return Err(unavailable());}
    let started=clock()?;
    let expected=read_credential(store,policy,&headers,&path,started)?;
    if read_credential(store,policy,&headers,&path,started)?!=expected{return Err(unavailable());}
    // Legacy owner/read check precedes parsing the body. The writer repeats
    // both exact facts inside its eventual immediate transaction.
    let identity=|db:&Connection|->Result<(String,String),NativeReadReply>{
        db.query_row("SELECT username,role FROM main.users WHERE id=?1 COLLATE BINARY",[expected.user()],|r|Ok((r.get(0)?,r.get(1)?)))
            .map_err(|_|unavailable())
    };
    let (username,role)=identity(&store.connection)?;
    if role!="owner"{return Err(reply(403,"owner required"));}
    if !observed_direct_capabilities(&store.connection,expected.user()).map_err(|_|unavailable())?.read(){
        return Err(reply(403,"read_capability_disabled"));
    }
    let raw=pending.read_body().map_err(super::receive_refusal)?;
    let body:Value=serde_json::from_slice(raw.body()).map_err(|_|reply(400,"invalid JSON"))?;
    let obj=body.as_object().ok_or_else(||reply(400,"invalid JSON"))?;
    if obj.keys().any(|k|k!="retry_of_job_id"){return Err(reply(400,"secretary deep accepts only retry_of_job_id"));}
    let retry=match obj.get("retry_of_job_id"){
        None|Some(Value::Null)=>"",Some(Value::String(value))=>value.as_str(),_=>return Err(reply(400,"invalid secretary job id")),
    };
    let tx=writer.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_|unavailable())?;
    let now=clock()?;
    same_writer_credential(&tx,policy,&headers,&path,now,&expected)?;
    if identity(&tx)?!=(username.clone(),role.clone())||!observed_direct_capabilities(&tx,expected.user()).map_err(|_|unavailable())?.read(){return Err(unavailable());}
    let owner=AdmittedOwner::from_admission(expected.user()).ok_or_else(unavailable)?;
    let staged=stage_secretary_deep(&tx,&store.connection,&owner,&chat,retry,&format!("userio-web:{username}"),now).map_err(effect_error)?;
    let finished=clock()?;
    if finished<now{return Err(unavailable());}
    same_writer_credential(&tx,policy,&headers,&path,finished,&expected)?;
    if identity(&tx)?!=(username,role)||!observed_direct_capabilities(&tx,expected.user()).map_err(|_|unavailable())?.read(){return Err(unavailable());}
    tx.commit().map_err(|_|unavailable())?;
    if read_credential(store,policy,&headers,&path,clock()?)?!=expected{return Err(unavailable());}
    let body=staged.verify_committed(writer,&store.connection,&owner).map_err(effect_error)?;
    if read_credential(store,policy,&headers,&path,clock()?)?!=expected{return Err(unavailable());}
    Ok(NativeReadReply{status:202,body})
}
pub(super) fn serve_secretary_deep(pending:PendingPrimaryMcp<'_>,store:&ReadStore,writer:&mut Connection,policy:&SelectedAuthStartup)->NativeReadReply{
    serve(pending,store,writer,policy).unwrap_or_else(|r|r)
}

//! Actual SPA context settings and cache maintenance on retained direct
//! writer; public model labels come from the already selected read runtime.
use super::{raw_http_head::PendingPrimaryMcp,workspace_claim::{clock,read_credential,same_writer_credential},NativeReadReply};
use crate::{auth_startup_config::SelectedAuthStartup,owner_context_preference::mutation::{stage_context_preferences,ContextMutationError},
    read_process_startup::trusted_composition::NativeReadRuntimeHandle,AdmittedOwner};
use rusqlite::{Connection,TransactionBehavior};
use serde_json::json;

fn reply(status:u16,error:&str)->NativeReadReply{NativeReadReply{status,body:json!({"error":error})}}
fn unavailable()->NativeReadReply{reply(503,"context preference writer unavailable")}
fn effect_error(error:ContextMutationError)->NativeReadReply{match error{
    ContextMutationError::Invalid(reason)=>reply(400,&reason),_=>unavailable(),
}}
fn serve(pending:PendingPrimaryMcp<'_>,runtime:&NativeReadRuntimeHandle,writer:&mut Connection,policy:&SelectedAuthStartup)->Result<NativeReadReply,NativeReadReply>{
    let path=pending.head().raw_target().to_owned();
    if pending.head().method()!="POST"||path!="/v1/preferences/context"{return Err(reply(404,"not found"));}
    let store=runtime.retained_stage_store();
    let models=runtime.retained_stage_context_models().ok_or_else(unavailable)?;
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
    let raw=pending.read_body().map_err(super::receive_refusal)?;
    let tx=writer.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_|unavailable())?;
    let now=clock()?;
    same_writer_credential(&tx,policy,&headers,&path,now,&expected)?;
    let owner=AdmittedOwner::from_admission(expected.user()).ok_or_else(unavailable)?;
    let staged=stage_context_preferences(&tx,&store.connection,&owner,raw.body(),now).map_err(effect_error)?;
    let finished=clock()?;
    if finished<now{return Err(unavailable());}
    same_writer_credential(&tx,policy,&headers,&path,finished,&expected)?;
    tx.commit().map_err(|_|unavailable())?;
    if read_credential(store,policy,&headers,&path,clock()?)?!=expected{return Err(unavailable());}
    let mut context=staged.verify_committed(writer,&store.connection,&owner).map_err(effect_error)?;
    if read_credential(store,policy,&headers,&path,clock()?)?!=expected{return Err(unavailable());}
    context["models"]=json!({"text":models.text(),"image":models.image()});
    Ok(NativeReadReply{status:200,body:json!({"context":context})})
}
pub(super) fn serve_context_preferences(pending:PendingPrimaryMcp<'_>,runtime:&NativeReadRuntimeHandle,writer:&mut Connection,policy:&SelectedAuthStartup)->NativeReadReply{
    serve(pending,runtime,writer,policy).unwrap_or_else(|r|r)
}

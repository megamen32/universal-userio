//! Existing configured service-account-only secretary job progress.
use super::{raw_http_head::PendingPrimaryMcp,workspace_claim::{clock,read_credential,same_writer_credential,DirectCredential},NativeReadReply};
use crate::{auth_startup_config::SelectedAuthStartup,private_read_target::decode_path,
    secretary_store_read::worker_progress::{stage_progress,ProgressError},AdmittedOwner,ReadStore};
use rusqlite::{Connection,TransactionBehavior};
use serde_json::{json,Value};

fn reply(status:u16,error:&str)->NativeReadReply{NativeReadReply{status,body:json!({"error":error})}}
fn unavailable()->NativeReadReply{reply(503,"secretary writer unavailable")}
fn effect_error(error:ProgressError)->NativeReadReply{match error{
    ProgressError::Invalid(reason)=>reply(400,reason),
    ProgressError::Missing=>reply(400,"'secretary job not found'"),
    _=>unavailable(),
}}
fn serve(pending:PendingPrimaryMcp<'_>,store:&ReadStore,writer:&mut Connection,policy:&SelectedAuthStartup)->Result<NativeReadReply,NativeReadReply>{
    let path=pending.head().raw_target().to_owned();
    if pending.head().method()!="POST"{return Err(reply(404,"not found"));}
    let id=path.strip_prefix("/v1/workspace/secretary/deep-jobs/").and_then(|path|path.strip_suffix("/progress"))
        .map(|path|decode_path(path.trim_matches('/'))).ok_or_else(||reply(404,"not found"))?;
    let owned:Vec<_>=pending.head().header_pairs().map(|(k,v)|(k.to_owned(),v.to_owned())).collect();
    let headers:Vec<_>=owned.iter().map(|(k,v)|(k.as_str(),v.as_str())).collect();
    let inbound=policy.empty_inbound_registration_witness().ok_or_else(unavailable)?;
    if !inbound.proves_no_inbound_match_for(policy){return Err(unavailable());}
    let origin=format!("http://{}",headers.iter().find(|(k,_)|k.eq_ignore_ascii_case("host")).map(|(_,v)|*v).unwrap_or(""));
    if headers.iter().any(|(k,v)|k.eq_ignore_ascii_case("origin")&&!v.is_empty()&&*v!=origin){return Err(reply(403,"forbidden"));}
    if !store.connection.is_readonly("main").map_err(|_|unavailable())?||!writer.is_autocommit(){return Err(unavailable());}
    let started=clock()?;
    let expected=read_credential(store,policy,&headers,&path,started)?;
    // Personal stored bearer or web session is not the legacy service worker.
    if !matches!(&expected,DirectCredential::Configured(_)){return Err(reply(403,"service account required"));}
    if read_credential(store,policy,&headers,&path,started)?!=expected{return Err(unavailable());}
    let raw=pending.read_body().map_err(super::receive_refusal)?;
    let value:Value=serde_json::from_slice(raw.body()).map_err(|_|reply(400,"invalid JSON"))?;
    let tx=writer.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_|unavailable())?;
    let now=clock()?;
    same_writer_credential(&tx,policy,&headers,&path,now,&expected)?;
    let owner=AdmittedOwner::from_admission(expected.user()).ok_or_else(unavailable)?;
    // Legacy has no additional read/send setting gate for this service-only
    // acknowledgement: authorization is the actual configured worker token.
    let staged=stage_progress(&tx,&store.connection,&owner,&id,&value,now).map_err(effect_error)?;
    let finished=clock()?;
    if finished<now{return Err(unavailable());}
    same_writer_credential(&tx,policy,&headers,&path,finished,&expected)?;
    tx.commit().map_err(|_|unavailable())?;
    if read_credential(store,policy,&headers,&path,clock()?)?!=expected{return Err(unavailable());}
    let body=staged.verify_committed(writer,&store.connection,&owner).map_err(effect_error)?;
    if read_credential(store,policy,&headers,&path,clock()?)?!=expected{return Err(unavailable());}
    Ok(NativeReadReply{status:200,body})
}
pub(super) fn serve_secretary_progress(pending:PendingPrimaryMcp<'_>,store:&ReadStore,writer:&mut Connection,policy:&SelectedAuthStartup)->NativeReadReply{
    serve(pending,store,writer,policy).unwrap_or_else(|r|r)
}

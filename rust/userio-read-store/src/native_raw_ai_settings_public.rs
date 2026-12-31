//! Actual local BYOK public display and reset, no credential read/save,
//! no generator/model call, and no inferred live send/model capability.
use super::{raw_http_head::PendingPrimaryMcp,workspace_claim::{clock,read_credential,same_writer_credential},NativeReadReply};
use crate::{auth_startup_config::SelectedAuthStartup,ai_settings_public::{public_settings,stage_reset},AdmittedOwner,ReadStore};
use rusqlite::{Connection,TransactionBehavior};
use serde_json::json;

fn reply(status:u16,error:&str)->NativeReadReply{NativeReadReply{status,body:json!({"error":error})}}
fn unavailable()->NativeReadReply{reply(503,"AI settings writer unavailable")}
fn serve(pending:PendingPrimaryMcp<'_>,store:&ReadStore,writer:&mut Connection,policy:&SelectedAuthStartup)->Result<NativeReadReply,NativeReadReply>{
    let path=pending.head().raw_target().to_owned();
    let reset=path=="/v1/ai-settings/reset";
    if pending.head().method()!="POST"||!(path=="/v1/ai-settings"||reset){return Err(reply(404,"not found"));}
    let owned:Vec<_>=pending.head().header_pairs().map(|(k,v)|(k.to_owned(),v.to_owned())).collect();
    let headers:Vec<_>=owned.iter().map(|(k,v)|(k.as_str(),v.as_str())).collect();
    let inbound=policy.empty_inbound_registration_witness().ok_or_else(unavailable)?;
    if !inbound.proves_no_inbound_match_for(policy){return Err(unavailable());}
    let origin=format!("http://{}",headers.iter().find(|(k,_)|k.eq_ignore_ascii_case("host")).map(|(_,v)|*v).unwrap_or(""));
    if headers.iter().any(|(k,v)|k.eq_ignore_ascii_case("origin")&&!v.is_empty()&&*v!=origin){return Err(reply(403,"forbidden"));}
    if !store.connection.is_readonly("main").map_err(|_|unavailable())?||reset&&!writer.is_autocommit(){return Err(unavailable());}
    let started=clock()?;
    let expected=read_credential(store,policy,&headers,&path,started)?;
    if read_credential(store,policy,&headers,&path,started)?!=expected{return Err(unavailable());}
    let raw=pending.read_body().map_err(super::receive_refusal)?;
    if !reset{
        // Legacy public display parses the JSON but never uses a credential
        // value from it. The reset path has no JSON fields at all.
        serde_json::from_slice::<serde::de::IgnoredAny>(raw.body()).map_err(|_|reply(400,"invalid JSON"))?;
        let snapshot=store.connection.unchecked_transaction().map_err(|_|unavailable())?;
        if read_credential(store,policy,&headers,&path,clock()?)?!=expected{return Err(unavailable());}
        let owner=AdmittedOwner::from_admission(expected.user()).ok_or_else(unavailable)?;
        let body=public_settings(&snapshot,&owner).map_err(|_|unavailable())?;
        snapshot.commit().map_err(|_|unavailable())?;
        if read_credential(store,policy,&headers,&path,clock()?)?!=expected{return Err(unavailable());}
        return Ok(NativeReadReply{status:200,body});
    }
    let tx=writer.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_|unavailable())?;
    let now=clock()?;
    same_writer_credential(&tx,policy,&headers,&path,now,&expected)?;
    let owner=AdmittedOwner::from_admission(expected.user()).ok_or_else(unavailable)?;
    let staged=stage_reset(&tx,&store.connection,&owner).map_err(|_|unavailable())?;
    let finished=clock()?;
    if finished<now{return Err(unavailable());}
    same_writer_credential(&tx,policy,&headers,&path,finished,&expected)?;
    tx.commit().map_err(|_|unavailable())?;
    if read_credential(store,policy,&headers,&path,clock()?)?!=expected{return Err(unavailable());}
    let cleared=staged.verify_committed(writer,&store.connection,&owner).map_err(|_|unavailable())?;
    if read_credential(store,policy,&headers,&path,clock()?)?!=expected{return Err(unavailable());}
    Ok(NativeReadReply{status:200,body:json!({"cleared":cleared})})
}
pub(super) fn serve_ai_settings_public(pending:PendingPrimaryMcp<'_>,store:&ReadStore,writer:&mut Connection,policy:&SelectedAuthStartup)->NativeReadReply{
    serve(pending,store,writer,policy).unwrap_or_else(|r|r)
}

//! Existing personal auto-reply settings POST. Actual direct credential
//! observations and exact selected writer transaction are reused, not a
//! configured service owner or a provider-send permission.
use super::{raw_http_head::PendingPrimaryMcp,workspace_claim::{clock,read_credential,same_writer_credential,DirectCredential},NativeReadReply};
use crate::{auth_startup_config::SelectedAuthStartup,
    auto_reply_rule_mutation::{stage_auto_reply_mutation,preview_auto_reply_rules,MutationError},AdmittedOwner,ReadStore};
use rusqlite::{Connection,TransactionBehavior};
use serde_json::{json,Value};

fn reply(status:u16,error:&str)->NativeReadReply{NativeReadReply{status,body:json!({"error":error})}}
fn unavailable()->NativeReadReply{reply(503,"auto-reply writer unavailable")}
fn mutation_error(error:MutationError)->NativeReadReply{
    match error{
        MutationError::Invalid(reason)=>reply(400,reason),
        MutationError::Missing(reason)=>reply(404,reason),
        _=>unavailable(),
    }
}
fn serve(pending:PendingPrimaryMcp<'_>,store:&ReadStore,writer:&mut Connection,policy:&SelectedAuthStartup)->Result<NativeReadReply,NativeReadReply>{
    let path=pending.head().raw_target().to_owned();
    let preview=path=="/v1/auto-replies/preview";
    if !(path=="/v1/auto-replies"||preview)||pending.head().method()!="POST"{return Err(reply(404,"not found"));}
    let owned:Vec<_>=pending.head().header_pairs().map(|(k,v)|(k.to_owned(),v.to_owned())).collect();
    let headers:Vec<_>=owned.iter().map(|(k,v)|(k.as_str(),v.as_str())).collect();
    let inbound=policy.empty_inbound_registration_witness().ok_or_else(unavailable)?;
    if !inbound.proves_no_inbound_match_for(policy){return Err(unavailable());}
    let origin=format!("http://{}",headers.iter().find(|(k,_)|k.eq_ignore_ascii_case("host")).map(|(_,v)|*v).unwrap_or(""));
    if headers.iter().any(|(k,v)|k.eq_ignore_ascii_case("origin")&&!v.is_empty()&&*v!=origin){return Err(reply(403,"forbidden"));}
    if !store.connection.is_readonly("main").map_err(|_|unavailable())?||(!preview&&!writer.is_autocommit()){return Err(unavailable());}
    let started=clock()?;
    let expected=read_credential(store,policy,&headers,&path,started)?;
    if matches!(&expected,DirectCredential::Configured(_)){return Err(reply(403,"personal_login_required"));}
    if read_credential(store,policy,&headers,&path,started)?!=expected{return Err(unavailable());}
    let raw=pending.read_body().map_err(super::receive_refusal)?;
    let value:Value=serde_json::from_slice(raw.body()).map_err(|_|reply(400,"invalid_rule"))?;
    if preview{
        let snapshot=store.connection.unchecked_transaction().map_err(|_|unavailable())?;
        if read_credential(store,policy,&headers,&path,clock()?)?!=expected{return Err(unavailable());}
        let owner=AdmittedOwner::from_admission(expected.user()).ok_or_else(unavailable)?;
        let body=preview_auto_reply_rules(&snapshot,&owner,&value).map_err(mutation_error)?;
        snapshot.commit().map_err(|_|unavailable())?;
        if read_credential(store,policy,&headers,&path,clock()?)?!=expected{return Err(unavailable());}
        return Ok(NativeReadReply{status:200,body});
    }
    let tx=writer.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_|unavailable())?;
    let now=clock()?;
    same_writer_credential(&tx,policy,&headers,&path,now,&expected)?;
    let owner=AdmittedOwner::from_admission(expected.user()).ok_or_else(unavailable)?;
    let staged=stage_auto_reply_mutation(&tx,&store.connection,&owner,&value,now).map_err(mutation_error)?;
    let finished=clock()?;
    if finished<now{return Err(unavailable());}
    same_writer_credential(&tx,policy,&headers,&path,finished,&expected)?;
    tx.commit().map_err(|_|unavailable())?;
    if read_credential(store,policy,&headers,&path,clock()?)?!=expected{return Err(unavailable());}
    let body=staged.verify_committed(writer,&store.connection,&owner).map_err(mutation_error)?;
    if read_credential(store,policy,&headers,&path,clock()?)?!=expected{return Err(unavailable());}
    Ok(NativeReadReply{status:200,body})
}
pub(super) fn serve_auto_reply_rules(pending:PendingPrimaryMcp<'_>,store:&ReadStore,writer:&mut Connection,policy:&SelectedAuthStartup)->NativeReadReply{
    serve(pending,store,writer,policy).unwrap_or_else(|r|r)
}
